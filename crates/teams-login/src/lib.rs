//! Interactive Entra ID login in a native webview, like the Teams desktop sign-in window.

use std::cell::RefCell;
use std::rc::Rc;

use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use teams_core::auth::{self, Redirect};
use wry::WebViewBuilder;

/// Blocks on the main thread until the user finishes (or closes) the login window.
pub fn webview_login(authorize_url: &str) -> Option<Redirect> {
    let mut event_loop = EventLoopBuilder::<()>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Sign in to Microsoft Teams")
        .with_inner_size(tao::dpi::LogicalSize::new(480.0, 640.0))
        .build(&event_loop)
        .expect("login window");

    let result: Rc<RefCell<Option<Redirect>>> = Rc::default();
    let sink = result.clone();
    let _webview = WebViewBuilder::new()
        // Non-persistent data store: the Entra session must not outlive sign-out (tokens live in the Keychain).
        .with_incognito(true)
        .with_url(authorize_url)
        .with_navigation_handler(move |url| match auth::parse_redirect(&url) {
            Some(redirect) => {
                *sink.borrow_mut() = Some(redirect);
                let _ = proxy.send_event(());
                false
            }
            None => true,
        });
    #[cfg(not(target_os = "linux"))]
    let _webview = _webview.build(&window).expect("login webview");
    // wry's raw-handle `build` is X11-only on Linux; the GTK container works on X11 and Wayland.
    #[cfg(target_os = "linux")]
    let _webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        _webview.build_gtk(window.default_vbox().expect("tao gtk vbox")).expect("login webview")
    };

    event_loop.run_return(|event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(()) | Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                *control_flow = ControlFlow::Exit
            }
            _ => {}
        }
    });
    result.take()
}
