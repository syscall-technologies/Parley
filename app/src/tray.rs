//! The menu bar (tray) icon: Open, status, unread count, the call, Sign out, Quit. On macOS an
//! `NSStatusItem`; on Linux a StatusNotifierItem (`ksni`), which Ubuntu's AppIndicator
//! extension (and KDE, and most panels) shows.
//!
//! The icon is `app/assets/tray-icon.svg` (docs/assets.md). The menu is rebuilt from a
//! [`State`] the main window's `Shell` reports whenever it changes; with no window open there
//! is no session, so only Open and Quit are left. Menu clicks reach gpui through a channel.
#![cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]

#[cfg(any(target_os = "macos", target_os = "linux"))]
use gpui::Global;
use gpui::{App, Entity};
use teams_core::presence::{self, Availability};

use crate::shell::Shell;

/// The one place the tray icon comes from: an 18×18 pt monochrome template SVG.
const ICON_SVG: &str = include_str!("../assets/tray-icon.svg");

/// What the menu shows; reported by the `Shell`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Our own status, once known (`None`: signed out or not loaded yet).
    pub status: Option<Availability>,
    pub unread: usize,
    pub in_call: bool,
    pub signed_in: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Open,
    SetStatus(Availability),
    LeaveCall,
    SignOut,
    Quit,
}

#[derive(Debug, PartialEq)]
pub enum Entry {
    /// `command: None` is a disabled label.
    Item { title: String, command: Option<Command>, checked: bool },
    Submenu { title: String, items: Vec<Entry> },
    Separator,
}

fn item(title: impl Into<String>, command: Option<Command>) -> Entry {
    Entry::Item { title: title.into(), command, checked: false }
}

/// The menu for `state`, top to bottom.
pub fn entries(app_name: &str, state: &State) -> Vec<Entry> {
    let mut menu = vec![item(format!("Open {app_name}"), Some(Command::Open))];
    if let Some(current) = state.status {
        let items = presence::SELECTABLE
            .into_iter()
            .map(|a| Entry::Item {
                title: if a == Availability::Offline { "Appear offline".into() } else { a.label().into() },
                command: Some(Command::SetStatus(a)),
                checked: a.label() == current.label(),
            })
            .collect();
        menu.push(Entry::Separator);
        menu.push(Entry::Submenu { title: current.label().into(), items });
    }
    if state.unread > 0 || state.in_call {
        menu.push(Entry::Separator);
    }
    if state.unread > 0 {
        menu.push(item(format!("{} unread", state.unread), None));
    }
    if state.in_call {
        menu.push(item("In a call", None));
        menu.push(item("Leave call", Some(Command::LeaveCall)));
    }
    menu.push(Entry::Separator);
    if state.signed_in {
        menu.push(item("Sign out", Some(Command::SignOut)));
    }
    menu.push(item(format!("Quit {app_name}"), Some(Command::Quit)));
    menu
}

/// `svg` with an unread dot at its top-right corner, cut out of the artwork so it reads at 18 pt.
/// `None` if `svg` isn't a single `<svg>…</svg>` element.
fn with_dot(svg: &str) -> Option<String> {
    let open = svg.find("<svg")?;
    let body = open + svg[open..].find('>')? + 1;
    let close = svg.rfind("</svg>")?;
    if close < body {
        return None;
    }
    Some(format!(
        "{}<defs><mask id=\"tray-dot\"><rect width=\"18\" height=\"18\" fill=\"#fff\"/><circle cx=\"15\" cy=\"3\" r=\"4.5\" fill=\"#000\"/></mask></defs><g mask=\"url(#tray-dot)\">{}</g><circle cx=\"15\" cy=\"3\" r=\"3\"/>{}",
        &svg[..body],
        &svg[body..close],
        &svg[close..]
    ))
}

/// Puts the icon in the menu bar (once per process) and handles its menu. macOS only.
pub fn init(cx: &mut App) {
    #[cfg(target_os = "macos")]
    if let Some(tray) = mac::Tray::new(cx) {
        cx.set_global(tray);
    }
    #[cfg(target_os = "linux")]
    if let Some(tray) = linux::Tray::new(cx) {
        cx.set_global(tray);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = cx;
}

/// Follows the main window's `Shell` until it is released (the window closed).
pub fn attach(shell: &Entity<Shell>, cx: &mut App) {
    #[cfg(target_os = "macos")]
    use mac::Tray;
    #[cfg(target_os = "linux")]
    use linux::Tray;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        if !cx.has_global::<Tray>() {
            return;
        }
        cx.global_mut::<Tray>().shell = shell.downgrade();
        let state = shell.read(cx).tray_state(cx);
        Tray::show(state, cx);
        cx.observe(shell, |shell, cx| {
            let state = shell.read(cx).tray_state(cx);
            Tray::show(state, cx);
        })
        .detach();
        cx.observe_release(shell, |_, cx| Tray::show(State::default(), cx)).detach();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = (shell, cx);
}

fn run(command: Command, shell: Option<Entity<Shell>>, cx: &mut App) {
    match command {
        Command::Open => crate::show_main_window(cx),
        Command::SetStatus(a) => {
            if let Some(shell) = shell {
                shell.update(cx, |shell, cx| shell.set_status(Some(a), cx));
            }
        }
        Command::LeaveCall => {
            if let Some(shell) = shell {
                shell.update(cx, |shell, cx| shell.leave_call(cx));
            }
        }
        // The confirmation is a sheet on the main window (deferred: the window is shown first).
        Command::SignOut => {
            crate::show_main_window(cx);
            cx.defer(move |cx| {
                let (Some(shell), Some(window)) = (shell, crate::main_window(cx)) else { return };
                let _ = window.update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.confirm_sign_out(window, cx)));
            });
        }
        // The quit hook leaves a running call first (`Shell::watch_window`).
        Command::Quit => cx.quit(),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use gpui::{App, WeakEntity};
    use ksni::blocking::TrayMethods as _;
    use ksni::menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu};
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    use super::{Command, Entry, Global, ICON_SVG, State, entries, run, with_dot};
    use crate::shell::Shell;

    /// What the D-Bus service thread shows; its menu sends the commands back.
    struct Item {
        state: State,
        icon: Vec<ksni::Icon>,
        icon_unread: Vec<ksni::Icon>,
        tx: UnboundedSender<Command>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            crate::APP_ID.into()
        }

        fn title(&self) -> String {
            crate::APP_NAME.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            if self.state.unread > 0 { self.icon_unread.clone() } else { self.icon.clone() }
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            let description = if self.state.unread > 0 { format!("{} unread", self.state.unread) } else { String::new() };
            ksni::ToolTip { title: crate::APP_NAME.into(), description, ..Default::default() }
        }

        /// A click on the icon opens the window (a right click shows the menu).
        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.tx.send(Command::Open);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            items(&entries(crate::APP_NAME, &self.state))
        }
    }

    fn items(entries: &[Entry]) -> Vec<MenuItem<Item>> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Separator => MenuItem::Separator,
                Entry::Item { title, command, checked: true } => {
                    let command = *command;
                    CheckmarkItem { label: title.clone(), checked: true, enabled: command.is_some(), activate: activate(command), ..Default::default() }.into()
                }
                Entry::Item { title, command, .. } => {
                    let command = *command;
                    StandardItem { label: title.clone(), enabled: command.is_some(), activate: activate(command), ..Default::default() }.into()
                }
                Entry::Submenu { title, items: sub } => SubMenu { label: title.clone(), submenu: items(sub), ..Default::default() }.into(),
            })
            .collect()
    }

    fn activate(command: Option<Command>) -> Box<dyn Fn(&mut Item) + Send> {
        Box::new(move |item: &mut Item| {
            if let Some(c) = command {
                let _ = item.tx.send(c);
            }
        })
    }

    /// `svg` drawn white (GNOME's and KDE's panels are dark) as ARGB32, 22 and 44 px.
    fn pixmaps(svg: &str) -> Vec<ksni::Icon> {
        let svg = svg.replacen("<svg ", "<svg fill=\"#ffffff\" ", 1);
        let Ok(tree) = resvg::usvg::Tree::from_str(&svg, &Default::default()) else { return Vec::new() };
        [22u32, 44]
            .into_iter()
            .filter_map(|px| {
                let mut map = resvg::tiny_skia::Pixmap::new(px, px)?;
                let scale = px as f32 / tree.size().width();
                resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut map.as_mut());
                // Premultiplied RGBA → ARGB32 in network byte order (white, so un-premultiplying is moot).
                let data = map.data().chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
                Some(ksni::Icon { width: px as i32, height: px as i32, data })
            })
            .collect()
    }

    pub struct Tray {
        handle: ksni::blocking::Handle<Item>,
        shown: Option<State>,
        pub shell: WeakEntity<Shell>,
    }

    impl Global for Tray {}

    impl Tray {
        pub fn new(cx: &mut App) -> Option<Self> {
            let (tx, mut rx) = unbounded_channel();
            let icon = pixmaps(ICON_SVG);
            let icon_unread = with_dot(ICON_SVG).map(|s| pixmaps(&s)).unwrap_or_else(|| icon.clone());
            let item = Item { state: State::default(), icon, icon_unread, tx };
            // No StatusNotifierWatcher (GNOME without the AppIndicator extension): no icon, no error.
            let handle = match item.spawn() {
                Ok(h) => h,
                Err(e) => {
                    log::info!("tray: no status notifier host: {e}");
                    return None;
                }
            };
            cx.spawn(async move |cx| {
                while let Some(command) = rx.recv().await {
                    cx.update(|cx| {
                        let shell = cx.try_global::<Tray>().and_then(|t| t.shell.upgrade());
                        run(command, shell, cx);
                    });
                }
            })
            .detach();
            Some(Self { handle, shown: None, shell: WeakEntity::new_invalid() })
        }

        /// Shows `state`, updating the service only when it changed.
        pub fn show(state: State, cx: &mut App) {
            let Some(tray) = cx.try_global::<Tray>() else { return };
            if tray.shown.as_ref() == Some(&state) {
                return;
            }
            let s = state.clone();
            tray.handle.update(move |item| item.state = s);
            cx.global_mut::<Tray>().shown = Some(state);
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn icons_render_white_with_the_unread_dot() {
            let plain = super::pixmaps(super::ICON_SVG);
            let dot = super::pixmaps(&super::with_dot(super::ICON_SVG).unwrap());
            assert_eq!(plain.iter().map(|i| i.width).collect::<Vec<_>>(), [22, 44]);
            // ARGB: some opaque white pixels, and the dot's corner is drawn only with the dot.
            assert!(plain[0].data.chunks_exact(4).any(|p| p == [255, 255, 255, 255]));
            let corner = |i: &ksni::Icon| i.data[(3 * 22 + 19) * 4];
            assert!(corner(&dot[0]) > 128 && corner(&plain[0]) < 128);
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use gpui::{App, WeakEntity};
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
    use objc2_foundation::{NSData, NSSize, NSString};
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    use super::{Command, Entry, Global, ICON_SVG, State, entries, run, with_dot};
    use crate::shell::Shell;

    define_class!(
        /// Target of the menu items: sends the clicked item's tag (an index into `Tray::commands`).
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ParleyTrayTarget"]
        #[ivars = UnboundedSender<isize>]
        struct Target;

        unsafe impl NSObjectProtocol for Target {}

        impl Target {
            #[unsafe(method(trayItemClicked:))]
            fn clicked(&self, item: &NSMenuItem) {
                let _ = self.ivars().send(item.tag());
            }
        }
    );

    pub struct Tray {
        item: Retained<NSStatusItem>,
        /// Menu items hold their target weakly.
        target: Retained<Target>,
        icon: Retained<NSImage>,
        icon_unread: Retained<NSImage>,
        shown: Option<State>,
        /// What each menu item's tag runs.
        commands: Vec<Command>,
        pub shell: WeakEntity<Shell>,
    }

    impl Global for Tray {}

    impl Tray {
        pub fn new(cx: &mut App) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let Some(icon) = image(ICON_SVG, mtm) else {
                log::error!("tray: app/assets/tray-icon.svg is not a valid SVG image");
                return None;
            };
            let icon_unread = with_dot(ICON_SVG).and_then(|svg| image(&svg, mtm)).unwrap_or_else(|| icon.clone());
            let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            if let Some(button) = item.button(mtm) {
                button.setImage(Some(&icon));
                button.setToolTip(Some(&NSString::from_str(crate::APP_NAME)));
            }
            let (tx, mut rx) = unbounded_channel();
            let target: Retained<Target> = unsafe { msg_send![super(mtm.alloc::<Target>().set_ivars(tx)), init] };
            cx.spawn(async move |cx| {
                while let Some(tag) = rx.recv().await {
                    cx.update(|cx| {
                        let tray = cx.global::<Tray>();
                        let Some(&command) = usize::try_from(tag).ok().and_then(|i| tray.commands.get(i)) else { return };
                        let shell = tray.shell.upgrade();
                        run(command, shell, cx);
                    });
                }
            })
            .detach();
            let mut tray = Self { item, target, icon, icon_unread, shown: None, commands: Vec::new(), shell: WeakEntity::new_invalid() };
            tray.rebuild(State::default());
            debug_script(cx);
            Some(tray)
        }

        /// Shows `state`, rebuilding the menu only when it changed.
        pub fn show(state: State, cx: &mut App) {
            if cx.has_global::<Tray>() && cx.global::<Tray>().shown.as_ref() != Some(&state) {
                cx.global_mut::<Tray>().rebuild(state);
            }
        }

        fn rebuild(&mut self, state: State) {
            let Some(mtm) = MainThreadMarker::new() else { return };
            self.commands.clear();
            let menu = self.menu(&entries(crate::APP_NAME, &state), mtm);
            self.item.setMenu(Some(&menu));
            if let Some(button) = self.item.button(mtm) {
                button.setImage(Some(if state.unread > 0 { &self.icon_unread } else { &self.icon }));
            }
            self.shown = Some(state);
        }

        fn menu(&mut self, entries: &[Entry], mtm: MainThreadMarker) -> Retained<NSMenu> {
            let menu = NSMenu::new(mtm);
            for entry in entries {
                let item = match entry {
                    Entry::Separator => NSMenuItem::separatorItem(mtm),
                    Entry::Item { title, command, checked } => {
                        let action = command.is_some().then_some(sel!(trayItemClicked:));
                        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), &NSString::from_str(title), action, &NSString::new()) };
                        if let Some(command) = command {
                            // SAFETY: `self.target` outlives the menu (both live in the tray global).
                            unsafe { item.setTarget(Some(&self.target)) };
                            item.setTag(self.commands.len() as isize);
                            self.commands.push(*command);
                        }
                        item.setState(if *checked { NSControlStateValueOn } else { NSControlStateValueOff });
                        item
                    }
                    Entry::Submenu { title, items } => {
                        let title = NSString::from_str(title);
                        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), &title, None, &NSString::new()) };
                        let submenu = self.menu(items, mtm);
                        submenu.setTitle(&title);
                        item.setSubmenu(Some(&submenu));
                        item
                    }
                };
                menu.addItem(&item);
            }
            menu
        }
    }

    /// Dev aid for automated checks while a menu bar manager hides the icon:
    /// `PARLEY_DEBUG_TRAY="20:Busy;25:close;30:Open Parley;40:shot:/tmp/tray.png;45:Quit Parley"`
    /// presses the menu item with that title (submenus too) that many seconds after start, through
    /// the real menu; `close` closes the window, `shot:<path>` saves the menu bar button as PNG.
    /// Each step logs the menu.
    fn debug_script(cx: &mut App) {
        let Ok(script) = std::env::var("PARLEY_DEBUG_TRAY") else { return };
        for step in script.split(';') {
            let Some((secs, what)) = step.split_once(':') else { continue };
            let (Ok(secs), what) = (secs.trim().parse::<f64>(), what.to_string()) else { continue };
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_secs_f64(secs)).await;
                cx.update(|cx| debug_step(&what, cx));
            })
            .detach();
        }
    }

    fn debug_step(what: &str, cx: &mut App) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let tray = cx.global::<Tray>();
        let Some(menu) = tray.item.menu(mtm) else { return };
        log::info!("tray debug: {what}; windows: {}; menu: {}", cx.windows().len(), describe(&menu));
        if what == "close" {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        } else if let Some(path) = what.strip_prefix("shot:") {
            let Some(button) = tray.item.button(mtm) else { return };
            let Some(rep) = button.bitmapImageRepForCachingDisplayInRect(button.bounds()) else { return };
            button.cacheDisplayInRect_toBitmapImageRep(button.bounds(), &rep);
            let png = unsafe { rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new()) };
            if let Some(png) = png {
                let _ = std::fs::write(path, png.to_vec());
            }
        } else if !press(&menu, what) {
            log::warn!("tray debug: no item {what:?}");
        }
    }

    fn describe(menu: &NSMenu) -> String {
        let items: Vec<String> = menu
            .itemArray()
            .iter()
            .map(|item| {
                let mark = if item.state() == NSControlStateValueOn { "✓" } else { "" };
                match item.submenu() {
                    Some(sub) => format!("{} [{}]", item.title(), describe(&sub)),
                    None if item.isSeparatorItem() => "—".into(),
                    None => format!("{mark}{}", item.title()),
                }
            })
            .collect();
        items.join(" | ")
    }

    fn press(menu: &NSMenu, title: &str) -> bool {
        for (i, item) in menu.itemArray().iter().enumerate() {
            if item.submenu().is_none() && item.title().to_string() == title {
                menu.performActionForItemAtIndex(i as isize);
                return true;
            }
            if let Some(sub) = item.submenu()
                && press(&sub, title)
            {
                return true;
            }
        }
        false
    }

    /// A template image from SVG data (macOS tints it for light and dark menu bars).
    fn image(svg: &str, mtm: MainThreadMarker) -> Option<Retained<NSImage>> {
        let data = NSData::with_bytes(svg.as_bytes());
        let image = NSImage::initWithData(mtm.alloc(), &data)?;
        image.setSize(NSSize::new(18., 18.));
        image.setTemplate(true);
        Some(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(entries: &[Entry]) -> Vec<Command> {
        entries
            .iter()
            .flat_map(|e| match e {
                Entry::Item { command, .. } => command.iter().copied().collect(),
                Entry::Submenu { items, .. } => commands(items),
                Entry::Separator => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn no_session_has_open_and_quit_only() {
        let menu = entries("Parley", &State::default());
        assert_eq!(menu, vec![item("Open Parley", Some(Command::Open)), Entry::Separator, item("Quit Parley", Some(Command::Quit))]);
    }

    #[test]
    fn status_submenu_checks_the_current_status() {
        let menu = entries("Parley", &State { status: Some(Availability::BusyIdle), ..Default::default() });
        let Some(Entry::Submenu { title, items }) = menu.iter().find(|e| matches!(e, Entry::Submenu { .. })) else { panic!("no status submenu") };
        assert_eq!(title, "Busy");
        let checked: Vec<&str> = items.iter().filter_map(|e| match e { Entry::Item { title, checked: true, .. } => Some(title.as_str()), _ => None }).collect();
        assert_eq!(checked, ["Busy"]);
        assert!(items.iter().any(|e| matches!(e, Entry::Item { title, command: Some(Command::SetStatus(Availability::Offline)), .. } if title == "Appear offline")));
    }

    #[test]
    fn unread_and_call() {
        let menu = entries("Parley", &State { status: None, unread: 3, in_call: true, signed_in: true });
        assert!(menu.contains(&item("3 unread", None)));
        assert!(menu.contains(&item("In a call", None)));
        assert_eq!(commands(&menu), [Command::Open, Command::LeaveCall, Command::SignOut, Command::Quit]);
        assert!(!entries("Parley", &State::default()).iter().any(|e| matches!(e, Entry::Item { title, .. } if title.contains("unread"))));
    }

    #[test]
    fn dot_wraps_the_artwork() {
        let dotted = with_dot(ICON_SVG).expect("icon is one <svg> element");
        assert!(dotted.starts_with(&ICON_SVG[..ICON_SVG.find('>').unwrap() + 1]));
        assert!(dotted.contains("<g mask=\"url(#tray-dot)\">"));
        assert!(dotted.trim_end().ends_with("<circle cx=\"15\" cy=\"3\" r=\"3\"/></svg>"));
        assert_eq!(with_dot("<svg/>"), None);
        assert_eq!(with_dot("not svg"), None);
    }
}
