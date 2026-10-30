//! Teams message content → display HTML.
//!
//! Teams sends HTML with its own microdata (`itemtype="http://schema.skype.com/..."`).
//! The GUI's HTML view handles standard tags; this rewrites the Teams-specific
//! parts into standard HTML and summarises non-HTML message types.

use std::sync::LazyLock;

use regex::Regex;

use crate::chat::Message;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).unwrap());
    };
}

re!(EMOJI_IMG, r#"<img\b[^>]*schema\.skype\.com/Emoji"[^>]*>"#);
re!(ALT, r#"\balt="([^"]*)""#);
re!(MENTION, r#"(?s)<span\b[^>]*schema\.skype\.com/Mention"[^>]*?itemid="([^"]*)"[^>]*>(.*?)</span>"#);
re!(MENTION_ID_FIRST, r#"(?s)<span\b[^>]*?itemid="([^"]*)"[^>]*schema\.skype\.com/Mention"[^>]*>(.*?)</span>"#);
re!(REPLY_AUTHOR, r#"(?s)<strong\b[^>]*itemprop="mri"[^>]*>(.*?)</strong>"#);
re!(CODE_EDITOR_MARKER, r#"(?s)<p\b[^>]*schema\.skype\.com/CodeBlockEditor"[^>]*>.*?</p>"#);

/// What the conversation view should show for a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Display {
    /// Rich content to render as HTML.
    Html(String),
    /// A one-line system notice (calls, members joining, topic changes...).
    Notice(String),
    Deleted,
}

pub fn display(m: &Message) -> Display {
    if m.is_deleted() {
        return Display::Deleted;
    }
    match m.message_type.as_str() {
        "RichText/Html" | "RichText" => Display::Html(to_display_html(&m.content)),
        "Text" => Display::Html(format!("<p>{}</p>", escape(&m.content).replace('\n', "<br>"))),
        "Event/Call" => Display::Notice(call_notice(&m.content)),
        "RichText/Media_CallRecording" => Display::Notice("Meeting recording available".into()),
        "RichText/Media_CallTranscript" => Display::Notice("Meeting transcript available".into()),
        "ThreadActivity/AddMember" | "ThreadActivity/MemberJoined" => Display::Notice("Someone was added to the chat".into()),
        "ThreadActivity/DeleteMember" | "ThreadActivity/MemberLeft" => Display::Notice("Someone left the chat".into()),
        "ThreadActivity/TopicUpdate" => Display::Notice(format!("Chat renamed to \"{}\"", xml_value(&m.content, "value").unwrap_or_default())),
        t if t.starts_with("ThreadActivity/") => Display::Notice(format!("Chat updated ({})", &t["ThreadActivity/".len()..])),
        t => Display::Notice(format!("Unsupported message ({t})")),
    }
}

/// Rewrites Teams microdata into plain HTML.
pub fn to_display_html(html: &str) -> String {
    let html = EMOJI_IMG.replace_all(html, |c: &regex::Captures| {
        ALT.captures(&c[0]).map(|a| a[1].to_string()).unwrap_or_default()
    });
    let mention = |c: &regex::Captures| format!(r#"<a href="mention:{}">{}</a>"#, &c[1], &c[2]);
    let html = MENTION.replace_all(&html, mention);
    let html = MENTION_ID_FIRST.replace_all(&html, mention);
    let html = REPLY_AUTHOR.replace_all(&html, "<p><b>$1</b></p>");
    let html = CODE_EDITOR_MARKER.replace_all(&html, "");
    html.into_owned()
}

fn call_notice(xml: &str) -> String {
    let kind = if xml.contains("<meetingType>") || xml.contains("<meetingDetails>") { "Meeting" } else { "Call" };
    match (xml.contains("<ended"), xml_value(xml, "duration")) {
        (true, Some(d)) => format!("{kind} ended · {}", format_duration(&d)),
        (true, None) => format!("{kind} ended"),
        _ => format!("{kind} started"),
    }
}

/// Text of the first `<tag>...</tag>` in a small XML fragment.
fn xml_value(xml: &str, tag: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(xml[start..end].to_string())
}

/// Call durations come as seconds (possibly fractional) or ISO-8601 `PT1H2M3S`.
fn format_duration(d: &str) -> String {
    let secs = d.parse::<f64>().map(|s| s as u64).ok().or_else(|| {
        let rest = d.strip_prefix("PT")?;
        let (mut total, mut num) = (0u64, String::new());
        for ch in rest.chars() {
            match ch {
                'H' => total += num.parse::<f64>().ok()? as u64 * 3600,
                'M' => total += num.parse::<f64>().ok()? as u64 * 60,
                'S' => total += num.parse::<f64>().ok()? as u64,
                _ => {
                    num.push(ch);
                    continue;
                }
            }
            num.clear();
        }
        Some(total)
    });
    match secs {
        Some(s) if s >= 3600 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        Some(s) if s >= 60 => format!("{}m {}s", s / 60, s % 60),
        Some(s) => format!("{s}s"),
        None => d.to_string(),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_becomes_unicode() {
        let html = r#"<p>ok <span class="animated-emoticon-20-smile" title="Smile" type="smile"><img itemscope="" itemtype="http://schema.skype.com/Emoji" itemid="smile" src="https://statics.teams.cdn.office.net/x.png" title="Smile" alt="🙂" style="width:20px; height:20px"></span></p>"#;
        let out = to_display_html(html);
        assert!(out.contains("🙂"), "{out}");
        assert!(!out.contains("<img"), "{out}");
    }

    #[test]
    fn mention_becomes_link_either_attribute_order() {
        let a = r#"<p><span itemtype="http://schema.skype.com/Mention" itemscope="" itemid="0">Jane Doe</span> hi</p>"#;
        let b = r#"<p><span itemscope="" itemid="1" itemtype="http://schema.skype.com/Mention">Bob</span></p>"#;
        assert_eq!(to_display_html(a), r#"<p><a href="mention:0">Jane Doe</a> hi</p>"#);
        assert_eq!(to_display_html(b), r#"<p><a href="mention:1">Bob</a></p>"#);
    }

    #[test]
    fn reply_author_on_own_line() {
        let html = r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="1"><strong itemprop="mri" itemid="8:orgid:x">Jane Doe</strong><span itemprop="time" itemid="1"></span><p itemprop="preview">question?</p></blockquote>answer"#;
        let out = to_display_html(html);
        assert!(out.contains("<p><b>Jane Doe</b></p>"), "{out}");
        assert!(out.contains("question?") && out.ends_with("answer"));
    }

    #[test]
    fn code_editor_marker_dropped() {
        let html = "<p itemtype=\"http://schema.skype.com/CodeBlockEditor\" id=\"x\">\n&nbsp;</p>\n<pre class=\"language-plaintext\"><code>ls -la</code></pre>";
        assert_eq!(to_display_html(html), "\n<pre class=\"language-plaintext\"><code>ls -la</code></pre>");
    }

    #[test]
    fn ams_image_kept() {
        let html = r#"<p><img src="https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-nde-d1-abc/views/imgo" itemtype="http://schema.skype.com/AMSImage" width="470" height="149" alt="image"></p>"#;
        assert_eq!(to_display_html(html), html);
    }

    fn msg(t: &str, content: &str) -> Message {
        Message { message_type: t.into(), content: content.into(), ..Default::default() }
    }

    #[test]
    fn notices() {
        let call = "<partlist alt=\"\"></partlist><ended/><duration>754.2</duration>";
        assert_eq!(display(&msg("Event/Call", call)), Display::Notice("Call ended · 12m 34s".into()));
        let meeting = "<meetingDetails><meetingType>x</meetingType></meetingDetails><callEventType>callStarted</callEventType>";
        assert_eq!(display(&msg("Event/Call", meeting)), Display::Notice("Meeting started".into()));
        let topic = "<topicupdate><eventtime>1</eventtime><initiator>8:orgid:a</initiator><value>New name</value></topicupdate>";
        assert_eq!(display(&msg("ThreadActivity/TopicUpdate", topic)), Display::Notice("Chat renamed to \"New name\"".into()));
        assert_eq!(display(&msg("Text", "a<b\nc")), Display::Html("<p>a&lt;b<br>c</p>".into()));
    }

    #[test]
    fn duration_formats() {
        assert_eq!(format_duration("PT1H2M3S"), "1h 2m");
        assert_eq!(format_duration("45"), "45s");
    }
}
