//! Small OS integrations gpui doesn't cover: dock badge, user idle time, the share outline.

/// Shows `count` on the app's dock icon (hidden at 0). Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn set_badge(count: usize) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else { return };
    let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
    NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(label.as_deref());
}

#[cfg(not(target_os = "macos"))]
pub fn set_badge(_count: usize) {}

/// Gives a bare `target/*/parley` run the Parley Dock icon (and About alert icon); a
/// Parley.app bundle already has it from Info.plist. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn set_app_icon() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    if std::env::current_exe().is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/")) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(include_bytes!("../assets/Parley.icns"));
    if let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data) {
        // SAFETY: main thread (checked above); the image is retained by the app.
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&icon)) };
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_app_icon() {}

/// The accent colour chosen in System Settings as `0xRRGGBB`, or `None` for "Multicolor" (no
/// `AppleAccentColor` default), where the app picks its own. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn system_accent() -> Option<u32> {
    use objc2_app_kit::{NSColor, NSColorSpace};
    use objc2_foundation::{NSString, NSUserDefaults};

    NSUserDefaults::standardUserDefaults().objectForKey(&NSString::from_str("AppleAccentColor"))?;
    let c = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let byte = |v: f64| (v.clamp(0., 1.) * 255.).round() as u32;
    Some(byte(c.redComponent()) << 16 | byte(c.greenComponent()) << 8 | byte(c.blueComponent()))
}

#[cfg(not(target_os = "macos"))]
pub fn system_accent() -> Option<u32> {
    None
}

/// Accessibility's Reduce Transparency: the window stays opaque.
#[cfg(target_os = "macos")]
pub fn reduce_transparency() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

#[cfg(not(target_os = "macos"))]
pub fn reduce_transparency() -> bool {
    true
}

/// Accessibility's Reduce Motion: no slides, fades at most.
#[cfg(target_os = "macos")]
pub fn reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(target_os = "macos"))]
pub fn reduce_motion() -> bool {
    false
}

/// Seconds since the last keyboard/mouse input anywhere on the system.
#[cfg(target_os = "macos")]
pub fn idle_seconds() -> f64 {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(source_state: i32, event_type: u32) -> f64;
    }
    const HID_SYSTEM_STATE: i32 = 1;
    const ANY_INPUT_EVENT: u32 = u32::MAX;
    // SAFETY: plain C query with no pointers.
    unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, ANY_INPUT_EVENT) }
}

#[cfg(not(target_os = "macos"))]
pub fn idle_seconds() -> f64 {
    0.0
}

/// The system alert sound: our cue when someone enters a meeting's lobby.
#[cfg(target_os = "macos")]
pub fn alert_sound() {
    objc2_app_kit::NSBeep();
}

#[cfg(not(target_os = "macos"))]
pub fn alert_sound() {}

/// A gpui window's `NSWindow`.
#[cfg(target_os = "macos")]
fn ns_window(window: &gpui::Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    // SAFETY: gpui's AppKit handle points at its live content view, on the main thread.
    let view = unsafe { h.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    view.window()
}

/// Two drawables instead of gpui's three for the window's `CAMetalLayer`: each is a full-window
/// BGRA surface (56 MB at 5120×2820). `PARLEY_DEBUG_DRAWABLES=3` keeps gpui's (A/B checks).
#[cfg(target_os = "macos")]
pub fn double_buffer(window: &gpui::Window) {
    use objc2::{msg_send, runtime::AnyObject};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let count: usize = std::env::var("PARLEY_DEBUG_DRAWABLES").ok().and_then(|n| n.parse().ok()).filter(|n| (2..=3).contains(n)).unwrap_or(2);
    let Some(RawWindowHandle::AppKit(h)) = HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()) else { return };
    // SAFETY: gpui's AppKit handle points at its live content view, whose backing layer is the CAMetalLayer it draws into.
    let view = unsafe { h.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    let Some(layer) = view.layer() else { return };
    let layer: &AnyObject = &layer;
    if layer.class().name().to_str() == Ok("CAMetalLayer") {
        unsafe {
            let _: () = msg_send![layer, setMaximumDrawableCount: count];
            let now: usize = msg_send![layer, maximumDrawableCount];
            log::debug!("window drawables: {now}");
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn double_buffer(_window: &gpui::Window) {}

/// Closes like the red button (⌘W), so the window's should-close hook runs: the call window
/// leaves the call, the main window hides during one. On the next run loop pass: called inside
/// the window's update, gpui could not run the hook (it would close without it).
#[cfg(target_os = "macos")]
pub fn perform_close(window: &mut gpui::Window) {
    use objc2::{msg_send, runtime::AnyObject, sel};
    match ns_window(window) {
        Some(w) => unsafe {
            let _: () = msg_send![&*w, performSelector: sel!(performClose:), withObject: std::ptr::null::<AnyObject>(), afterDelay: 0.0f64];
        },
        None => window.remove_window(),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn perform_close(window: &mut gpui::Window) {
    window.remove_window();
}

/// Takes the window off screen without closing it (`activate_window` brings it back).
#[cfg(target_os = "macos")]
pub fn hide_window(window: &gpui::Window) {
    if let Some(w) = ns_window(window) {
        w.orderOut(None);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn hide_window(window: &gpui::Window) {
    window.minimize_window();
}

/// The red outline Teams draws around what we share: a borderless, transparent, click-through
/// window over the display or window. Our own windows are excluded from the capture, so it
/// never shows in the shared picture. Main thread only; closes on drop.
#[cfg(target_os = "macos")]
pub struct ShareOutline {
    window: objc2::rc::Retained<objc2_app_kit::NSWindow>,
    /// `CGWindowID` to follow, for a shared window.
    follow: Option<u32>,
}

#[cfg(target_os = "macos")]
impl ShareOutline {
    const BORDER: f64 = 4.;

    pub fn new(source: &teams_media::screen::Source) -> Option<Self> {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSBackingStoreType, NSBox, NSBoxType, NSColor, NSFloatingWindowLevel, NSTitlePosition, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};

        let mtm = MainThreadMarker::new()?;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                objc2_foundation::NSRect::ZERO,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: we own the window through `Retained` and close it in `drop`.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSFloatingWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let frame = NSBox::new(mtm);
        frame.setBoxType(NSBoxType::Custom);
        frame.setTitlePosition(NSTitlePosition::NoTitle);
        frame.setBorderWidth(Self::BORDER);
        frame.setBorderColor(&NSColor::colorWithSRGBRed_green_blue_alpha(0xc4 as f64 / 255., 0x31 as f64 / 255., 0x4b as f64 / 255., 1.));
        frame.setFillColor(&NSColor::clearColor());
        window.setContentView(Some(&frame));
        let follow = (source.kind == teams_media::screen::SourceKind::Window).then_some(source.id);
        let outline = Self { window, follow };
        outline.place(source.frame);
        outline.window.orderFrontRegardless();
        Some(outline)
    }

    /// Moves onto the shared window's current frame (call every ~250 ms); no-op for a display.
    pub fn follow(&self) {
        if let Some(rect) = self.follow.and_then(window_bounds) {
            self.place(rect);
        }
    }

    /// `frame`: global points, top-left origin, as ScreenCaptureKit and CGWindowList give it.
    fn place(&self, (x, y, w, h): (f64, f64, f64, f64)) {
        use objc2_foundation::{NSPoint, NSRect, NSSize};

        let Some(mtm) = objc2::MainThreadMarker::new() else { return };
        // AppKit's origin is the bottom-left of the primary display.
        let Some(primary) = objc2_app_kit::NSScreen::screens(mtm).firstObject() else { return };
        let flipped = primary.frame().size.height - (y + h);
        // A window gets the outline around it; a display has it along its edges.
        let pad = if self.follow.is_some() { Self::BORDER } else { 0. };
        let rect = NSRect::new(NSPoint::new(x - pad, flipped - pad), NSSize::new(w + 2. * pad, h + 2. * pad));
        if self.window.frame() != rect {
            self.window.setFrame_display(rect, true);
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for ShareOutline {
    fn drop(&mut self) {
        self.window.close();
    }
}

/// A window's frame from the window server: global points, top-left origin.
#[cfg(target_os = "macos")]
fn window_bounds(id: u32) -> Option<(f64, f64, f64, f64)> {
    use objc2_core_foundation::{CFDictionary, CGRect};
    use objc2_core_graphics::{CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds};

    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)?;
    if list.count() == 0 {
        return None;
    }
    let mut rect = CGRect::default();
    // SAFETY: the list holds CFDictionaries, and kCGWindowBounds is a CFDictionary rect.
    unsafe {
        let info = &*(list.value_at_index(0) as *const CFDictionary);
        let bounds = info.value((kCGWindowBounds as *const objc2_core_foundation::CFString).cast()) as *const CFDictionary;
        if bounds.is_null() || !CGRectMakeWithDictionaryRepresentation(Some(&*bounds), &mut rect) {
            return None;
        }
    }
    Some((rect.origin.x, rect.origin.y, rect.size.width, rect.size.height))
}

/// Puts `text` and `html` on the clipboard together, like a browser copy (Teams' "Copy link":
/// the URL as text, its "Sender: preview" anchor as HTML). `false` where unsupported.
#[cfg(target_os = "macos")]
pub fn copy_rich(text: &str, html: &str) -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: AppKit's pasteboard type constants.
    let (html_type, text_type) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    pb.setString_forType(&NSString::from_str(html), html_type) && pb.setString_forType(&NSString::from_str(text), text_type)
}

#[cfg(not(target_os = "macos"))]
pub fn copy_rich(_text: &str, _html: &str) -> bool {
    false
}

/// The clipboard's HTML, if any (gpui only reads its text).
#[cfg(target_os = "macos")]
pub fn clipboard_html() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML};

    // SAFETY: AppKit's pasteboard type constant.
    NSPasteboard::generalPasteboard().stringForType(unsafe { NSPasteboardTypeHTML }).map(|s| s.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn clipboard_html() -> Option<String> {
    None
}

/// No outline on Linux yet (it would need a click-through override-redirect window).
#[cfg(not(target_os = "macos"))]
pub struct ShareOutline;

#[cfg(not(target_os = "macos"))]
impl ShareOutline {
    pub fn new(_: &teams_media::screen::Source) -> Option<Self> {
        None
    }

    pub fn follow(&self) {}
}
