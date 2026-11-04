mod avatar;
mod backend;
mod calendar;
mod call;
mod calls;
mod chat_list;
mod composer;
mod emoji_picker;
mod platform;
mod search;
mod settings;
#[cfg(target_os = "macos")]
mod share_picker;
mod conversation;
mod links;
mod shell;
mod stats;
mod theme;
mod video_tile;

use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use gpui_component::Root;
use teams_core::auth::{self, Pkce, Redirect};
use teams_core::session::{Session, http_client};

fn main() {
    env_logger::init();
    if std::env::args().nth(1).as_deref() == Some("--login") {
        std::process::exit(match login() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("sign-in failed: {e}");
                1
            }
        });
    }
    gpui_platform::application().with_assets(gpui_kit_assets::AllAssets).run(|cx: &mut App| {
        cx.set_app_identity("dev.msteams-rework.app", "msteams");
        gpui_component::init(cx);
        theme::apply(settings::ThemePref::System, None, cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(840.)), cx);
        // Dev aid for screenshots: the share picker alone, no call.
        #[cfg(target_os = "macos")]
        if std::env::var_os("MSTEAMS_DEBUG_SHARE_PICKER").is_some() {
            cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |window, cx| {
                let picker = cx.new(|cx| share_picker::SharePicker::new(window, cx));
                cx.new(|cx| Root::new(picker, window, cx))
            })
            .expect("open window");
            cx.activate(true);
            return;
        }
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let shell = cx.new(shell::Shell::new);
                shell.update(cx, |shell, cx| shell.watch_window(window, cx));
                cx.new(|cx| Root::new(shell, window, cx))
            },
        )
        .expect("open window");
        cx.activate(true);
    });
}

/// `msteams --login`: sign-in window in its own process (the webview needs the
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
