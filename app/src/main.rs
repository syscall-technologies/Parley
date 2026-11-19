mod avatar;
mod backend;
mod calendar;
mod call;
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
#[cfg(target_os = "macos")]
mod share_picker;
mod conversation;
mod links;
mod shell;
mod stats;
mod theme;
mod team_pages;
mod tray;
mod video_stage;
mod video_tile;

use gpui::{App, AppContext, Bounds, KeyBinding, Menu, MenuItem, PromptLevel, WindowBounds, WindowOptions, actions, px, size};
use gpui_component::Root;
use teams_core::auth::{self, Pkce, Redirect};
use teams_core::session::{Session, http_client};

/// The app's name as macOS shows it (app identity, menu bar, tray).
const APP_NAME: &str = "Parley";

actions!(parley, [About, Quit, Hide, HideOthers, ShowAll, ZoomIn, ZoomOut, ZoomReset]);

fn main() {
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
    let app = gpui_platform::application().with_assets(gpui_kit_assets::AllAssets);
    // Clicking the Dock icon with no window open brings the main window back.
    app.on_reopen(show_main_window);
    app.run(|cx: &mut App| {
        cx.set_app_identity("rs.parley.app", APP_NAME);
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
fn show_main_window(cx: &mut App) {
    cx.activate(true);
    if let Some(window) = cx.windows().into_iter().next() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let bounds = Bounds::centered(None, size(px(1280.), px(840.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        |window, cx| {
            let shell = cx.new(shell::Shell::new);
            shell.update(cx, |shell, cx| shell.watch_window(window, cx));
            tray::attach(&shell, cx);
            cx.new(|cx| Root::new(shell, window, cx))
        },
    )
    .expect("open window");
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
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None), KeyBinding::new("cmd-h", Hide, None), KeyBinding::new("alt-cmd-h", HideOthers, None)]);
    // Cmd++ arrives as cmd-= on US layouts and as cmd-shift-= or cmd-+ on others (AZERTY).
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-shift-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
    ]);
    cx.set_menus([Menu::new(APP_NAME).items([
        MenuItem::action(format!("About {APP_NAME}"), About),
        MenuItem::separator(),
        MenuItem::action(format!("Hide {APP_NAME}"), Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action(format!("Quit {APP_NAME}"), Quit),
    ]),
    Menu::new("View").items([
        MenuItem::action("Zoom In", ZoomIn),
        MenuItem::action("Zoom Out", ZoomOut),
        MenuItem::action("Actual Size", ZoomReset),
    ])]);
}

/// About Parley: name, version, tagline and the Microsoft disclaimer, as a native alert on the main window.
/// Deferred: a menu action runs inside the active window's update, where updating that
/// window again fails (silently, which is why the alert never showed).
fn about(cx: &mut App) {
    cx.defer(show_about);
}

fn show_about(cx: &mut App) {
    show_main_window(cx);
    let Some(window) = cx.windows().into_iter().next() else { return };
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
