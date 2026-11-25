//! Native notifications laid out like Teams': sender as the title, chat or "Team › Channel"
//! as the subtitle, the message as plain text, the sender's picture attached. gpui's own
//! `SystemNotification` has only title and body, so macOS posts through
//! `UNUserNotificationCenter` here (gpui's delegate still reports the click, by tag) and Linux
//! through `notify-rust` (image hint; clicks come back on [`clicks`]).

use std::path::{Path, PathBuf};

use teams_core::chat::Message;

/// One banner. `conv` is the tag: a newer banner for the same conversation replaces the older
/// one, and opening the conversation dismisses it.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub conv: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    /// The sender's picture (a cached avatar or a rendered initials PNG).
    pub image: Option<PathBuf>,
}

/// The message as Teams' banner text: plain text with mentions as names and emoji kept;
/// a message that is only a picture, GIF or sticker as "Sent an image" / "Sent a GIF" /
/// "Sent a sticker"; files as "📎 name"; cards as their text.
pub fn message_text(m: &Message, name: &dyn Fn(&str) -> Option<String>) -> String {
    let text = crate::shell::message_preview(m, name);
    if !text.is_empty() {
        return text;
    }
    let c = &m.content;
    if c.contains("schema.skype.com/Sticker") {
        "Sent a sticker".into()
    } else if c.contains("(GIF Image)") || c.contains("giphy.com") {
        "Sent a GIF".into()
    } else if c.contains("<img") {
        "Sent an image".into()
    } else if teams_core::richtext::attachments(m).iter().any(|a| a.image.is_some()) {
        "Sent an image".into()
    } else {
        String::new()
    }
}

/// Title and body of a chat message's banner, as Teams writes them: a 1:1 chat as the sender
/// and the text; a group chat (`group` = its name) as the name and "First name: text".
pub fn chat_lines(group: Option<&str>, sender: &str, text: &str) -> (String, String) {
    match group {
        None => (sender.to_string(), text.to_string()),
        Some(chat) => {
            let first = sender.split_whitespace().next().unwrap_or(sender);
            (chat.to_string(), format!("{first}: {text}"))
        }
    }
}

/// An Activity banner's title, in Teams' words: "Ann @mentioned you", "Ann replied in a thread",
/// "👍 Ann reacted to your message", "Ann posted a new message"; a missed call is just the caller.
pub fn activity_title(kind: &teams_core::activity::Kind, actor: &str, summary: &str) -> String {
    use teams_core::activity::Kind;
    match kind {
        Kind::Mention => format!("{actor} @mentioned you"),
        Kind::Reply => format!("{actor} replied in a thread"),
        Kind::Reaction(key) => format!("{} {actor} reacted to your message", teams_core::chat::reaction_emoji(key)),
        Kind::Call => actor.to_string(),
        _ => format!("{actor} {summary}"),
    }
}

fn notify_dir() -> Option<PathBuf> {
    let dir = dirs::cache_dir()?.join(teams_core::APP_DIR).join("notify");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// An initials avatar like the app's own (gpui-component's light identity colours), as a PNG
/// in the cache; made once per initials.
pub fn initials_png(name: &str) -> Option<PathBuf> {
    let initials = initials(&crate::avatar::initials_name(name));
    if initials.is_empty() {
        return None;
    }
    let hue = (gpui::hash(&gpui::SharedString::from(initials.clone())) % 12) as f32 * 30.;
    let hex = |l, c| {
        let rgba = gpui::Rgba::from(gpui_component::oklch(l, c, hue));
        format!("#{:02x}{:02x}{:02x}", (rgba.r * 255.).round() as u8, (rgba.g * 255.).round() as u8, (rgba.b * 255.).round() as u8)
    };
    let (bg, fg) = (hex(0.97, 0.032), hex(0.50, 0.145));
    let safe: String = initials.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    let path = notify_dir()?.join(format!("initials-{safe}-{}.png", hue as u32));
    if path.exists() {
        return Some(path);
    }
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><circle cx="64" cy="64" r="64" fill="{bg}"/><text x="64" y="64" dy="0.35em" text-anchor="middle" font-family="Helvetica Neue, Helvetica, Arial, DejaVu Sans, sans-serif" font-size="52" font-weight="600" fill="{fg}">{}</text></svg>"#,
        teams_core::richtext::escape(&initials)
    );
    let mut options = resvg::usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = resvg::usvg::Tree::from_str(&svg, &options).ok()?;
    let mut map = resvg::tiny_skia::Pixmap::new(128, 128)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::default(), &mut map.as_mut());
    map.save_png(&path).ok()?;
    Some(path)
}

/// gpui-component's initials: the first letters of the first two words, or the first two letters.
fn initials(name: &str) -> String {
    let words: String = name.split(' ').filter_map(|w| w.chars().next()).take(2).collect();
    let out = if words.chars().count() == 1 { name.chars().take(2).collect() } else { words };
    out.to_uppercase()
}

/// Posts `n` off the UI thread (an initials avatar may need the system fonts loaded first).
pub fn post(n: Notice, cx: &gpui::App) {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let title = if n.subtitle.is_empty() { n.title.clone() } else { format!("{} · {}", n.title, n.subtitle) };
        return cx.show_system_notification(gpui::SystemNotification { tag: n.conv.into(), title: title.into(), body: n.body.into(), actions: Vec::new() });
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let _ = cx;
        log::debug!("notification for {}: {} / {} / {} / {:?}", n.conv, n.title, n.subtitle, n.body, n.image);
        std::thread::Builder::new()
            .name("notification".into())
            .spawn(move || platform::post(n))
            .map_err(|e| log::warn!("notification thread: {e}"))
            .ok();
    }
}

/// A fresh copy of `image` for macOS, which moves an attachment's file into its own store.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn attachment_copy(image: &Path, conv: &str) -> Option<PathBuf> {
    let ext = image.extension()?.to_str()?;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    let safe: String = conv.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let copy = notify_dir()?.join(format!("{safe}-{ms}.{ext}"));
    std::fs::copy(image, &copy).ok()?;
    Some(copy)
}

#[cfg(target_os = "macos")]
mod platform {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSArray, NSBundle, NSError, NSString, NSURL};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationAttachment, UNNotificationRequest, UNNotificationSound,
        UNUserNotificationCenter,
    };

    use super::Notice;

    pub fn post(n: Notice) {
        // Outside a bundle (`cargo run`) the center aborts the process.
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return log::info!("notification not shown (not running from an app bundle): {} — {}", n.title, n.body);
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        // Asks once; later calls answer from the saved choice without a prompt.
        let auth = RcBlock::new(|granted: Bool, _: *mut NSError| {
            if !granted.as_bool() {
                log::info!("notifications not allowed");
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &auth);
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&n.title));
        content.setSubtitle(&NSString::from_str(&n.subtitle));
        content.setBody(&NSString::from_str(&n.body));
        content.setThreadIdentifier(&NSString::from_str(&n.conv));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        if let Some(copy) = n.image.as_deref().and_then(|p| super::attachment_copy(p, &n.conv)) {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&copy.to_string_lossy()));
            match unsafe { UNNotificationAttachment::attachmentWithIdentifier_URL_options_error(&NSString::from_str("avatar"), &url, None) } {
                Ok(attachment) => content.setAttachments(&NSArray::from_retained_slice(&[attachment])),
                Err(e) => log::warn!("notification avatar: {}", e.localizedDescription()),
            }
        }
        // A request replacing a delivered one only updates it in the list, with no banner: take
        // the old one away first, so each new message alerts (the thread id still groups them).
        center.removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&[NSString::from_str(&n.conv)]));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&n.conv), &content, None);
        let done = RcBlock::new(|e: *mut NSError| {
            if let Some(e) = unsafe { e.as_ref() } {
                log::warn!("notification not delivered: {}", e.localizedDescription());
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use super::Notice;

    /// Server ids of the banners on screen, by conversation, so a newer one replaces it.
    static SHOWN: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
    pub(super) static CLICKS: OnceLock<tokio::sync::mpsc::UnboundedSender<String>> = OnceLock::new();

    pub fn post(n: Notice) {
        let escape = teams_core::richtext::escape;
        let body = if n.subtitle.is_empty() { escape(&n.body) } else { format!("<b>{}</b>\n{}", escape(&n.subtitle), escape(&n.body)) };
        let mut builder = notify_rust::Notification::new();
        builder.appname(crate::APP_NAME).summary(&n.title).body(&body).icon(crate::APP_ID).action("default", "Open");
        if let Some(image) = &n.image {
            builder.image_path(&image.to_string_lossy());
        }
        if let Some(id) = SHOWN.lock().unwrap().get_or_insert_default().get(&n.conv) {
            builder.id(*id);
        }
        match builder.show() {
            Ok(handle) => {
                SHOWN.lock().unwrap().get_or_insert_default().insert(n.conv.clone(), handle.id());
                handle.wait_for_action(|action| {
                    if action == "default" {
                        if let Some(clicks) = CLICKS.get() {
                            let _ = clicks.send(n.conv.clone());
                        }
                    }
                });
            }
            Err(e) => log::warn!("notification not shown: {e}"),
        }
    }
}

/// Linux: conversations whose banner was clicked (macOS and others report through gpui).
#[cfg(target_os = "linux")]
pub fn clicks() -> Option<tokio::sync::mpsc::UnboundedReceiver<String>> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    platform::CLICKS.set(tx).ok().map(|_| rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(t: &str, content: &str) -> Message {
        Message { message_type: t.into(), content: content.into(), ..Default::default() }
    }

    #[test]
    fn banner_text_like_teams() {
        let names = |_: &str| None;
        let html = m(
            "RichText/Html",
            r#"<p>Hi <span itemtype="http://schema.skype.com/Mention" itemscope itemid="0">Jane Doe</span>, <b>ship</b> it&nbsp;<img itemtype="http://schema.skype.com/Emoji" alt="🚀" itemid="launch"> &amp; go</p>"#,
        );
        assert_eq!(message_text(&html, &names), "Hi Jane Doe, ship it 🚀 & go");
        let img = m("RichText/Html", r#"<p><img src="https://x.asyncgw.teams.microsoft.com/v1/objects/0-a/views/imgo" itemtype="http://schema.skype.com/AMSImage" width="10" height="10"></p>"#);
        assert_eq!(message_text(&img, &names), "Sent an image");
        let gif = m("RichText/Html", r#"<img src="https://media.giphy.com/a.gif" width="1" height="1" alt="Cat (GIF Image)">"#);
        assert_eq!(message_text(&gif, &names), "Sent a GIF");
        let sticker = m("RichText/Html", r#"<img src="https://s/x.png" alt="Bug squash" itemtype="http://schema.skype.com/Sticker">"#);
        assert_eq!(message_text(&sticker, &names), "Sent a sticker");
        let mut file = m("RichText/Html", "");
        file.properties = serde_json::json!({ "files": r#"[{"fileName":"plan.pdf","objectUrl":"https://contoso.sharepoint.com/plan.pdf"}]"# });
        assert_eq!(message_text(&file, &names), "📎 plan.pdf");
        let mut card = m("RichText/Html", "");
        card.properties = serde_json::json!({ "cards": r#"[{"contentType":"application/vnd.microsoft.card.adaptive","content":{"type":"AdaptiveCard","body":[{"type":"TextBlock","text":"Build failed"}]}}]"# });
        assert_eq!(message_text(&card, &names), "Build failed");
    }

    /// Shapes from real Teams banners (Notification Center records, 2026-11-25).
    #[test]
    fn lines_like_teams() {
        use teams_core::activity::Kind;
        assert_eq!(chat_lines(None, "David Bunting", "No worries 👍"), ("David Bunting".into(), "No worries 👍".into()));
        assert_eq!(chat_lines(Some("Joseph and Tristan"), "Joseph Ogwang", "Nope"), ("Joseph and Tristan".into(), "Joseph: Nope".into()));
        assert_eq!(activity_title(&Kind::Reaction("like".into()), "Kübra Aydın", ""), "👍 Kübra Aydın reacted to your message");
        assert_eq!(activity_title(&Kind::Mention, "Yannick C", "mentioned you"), "Yannick C @mentioned you");
        assert_eq!(activity_title(&Kind::Reply, "Sarah D", "replied"), "Sarah D replied in a thread");
        assert_eq!(activity_title(&Kind::Post, "cicd@x.com", "posted a new message"), "cicd@x.com posted a new message");
        assert_eq!(activity_title(&Kind::GroupMention, "Ann", "mentioned the channel"), "Ann mentioned the channel");
    }

    #[test]
    fn initials_like_the_app() {
        assert_eq!(initials("Jason Lee"), "JL");
        assert_eq!(initials("huacnlee"), "HU");
        assert_eq!(initials(""), "");
    }
}
