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
re!(ITEMID, r#"\bitemid="([^"]*)""#);
re!(MENTION, r#"(?s)<span\b[^>]*schema\.skype\.com/Mention"[^>]*?itemid="([^"]*)"[^>]*>(.*?)</span>"#);
re!(MENTION_ID_FIRST, r#"(?s)<span\b[^>]*?itemid="([^"]*)"[^>]*schema\.skype\.com/Mention"[^>]*>(.*?)</span>"#);
re!(CODE_EDITOR_MARKER, r#"(?s)<p\b[^>]*schema\.skype\.com/CodeBlockEditor"[^>]*>.*?</p>"#);
re!(TARGET, r#"<target>([^<]*)</target>"#);
re!(AMS_IMG, r#"<img\b[^>]*schema\.skype\.com/AMSImage"[^>]*>"#);
re!(IMG_SIZE, r#"\b(width|height)="(\d+)""#);
re!(SRC, r#"\bsrc="(https://[^"]*)""#);
re!(AMS_VIDEO, r#"(?s)<video\b[^>]*schema\.skype\.com/AMSVideo"[^>]*>.*?</video>"#);
re!(DURATION, r#"\bdata-duration="([^"]*)""#);
re!(EDGE_BLANK_PARAS, r#"^(?:\s*<p>(?:&nbsp;|\s|<br\s*/?>)*</p>)+|(?:<p>(?:&nbsp;|\s|<br\s*/?>)*</p>\s*)+$"#);

/// What the conversation view should show for a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Display {
    /// Rich content to render as HTML.
    Html(String),
    /// A one-line system notice (calls, members joining, topic changes...).
    Notice(String),
    Deleted,
}

/// `name` maps an MRI to a display name, for system events (members added, renames).
pub fn display(m: &Message, name: &dyn Fn(&str) -> Option<String>) -> Display {
    if m.is_deleted() {
        return Display::Deleted;
    }
    match m.message_type.as_str() {
        "RichText/Html" | "RichText" => {
            let mut html = String::new();
            if let Some(subject) = m.properties.get("subject").and_then(|s| s.as_str()).filter(|s| !s.is_empty()) {
                html.push_str(&format!("<h3>{}</h3>", escape(subject)));
            }
            html.push_str(&to_display_html(&m.content));
            for Attachment { name, url, .. } in attachments(m).into_iter().filter(|a| a.image.is_none()) {
                html.push_str(&format!(r#"<p>📎 <a href="{}">{}</a></p>"#, escape(&url), escape(&name)));
            }
            Display::Html(html)
        }
        "Text" => Display::Html(format!("<p>{}</p>", escape(&m.content).replace('\n', "<br>"))),
        "Event/Call" => Display::Notice(call_notice(&m.content)),
        "RichText/Media_CallRecording" => Display::Notice("Meeting recording available".into()),
        "RichText/Media_CallTranscript" => Display::Notice("Meeting transcript available".into()),
        // The cards are the body (`crate::cards`); the notice is for cards we can't read.
        "RichText/Media_Card" if !crate::cards::cards(m).is_empty() => Display::Html(String::new()),
        "RichText/Media_Card" => Display::Notice("Card message (cards are not displayed yet)".into()),
        "ThreadActivity/AddMember" | "ThreadActivity/MemberJoined" | "ThreadActivity/DeleteMember" | "ThreadActivity/MemberLeft" => {
            Display::Notice(member_notice(m, name))
        }
        "ThreadActivity/TopicUpdate" => {
            let who = xml_value(&m.content, "initiator").and_then(|mri| name(&mri)).unwrap_or_else(|| "Someone".into());
            Display::Notice(format!("{who} changed the group name to {}.", xml_value(&m.content, "value").unwrap_or_default()))
        }
        t if t.starts_with("ThreadActivity/") => Display::Notice(format!("Chat updated ({})", &t["ThreadActivity/".len()..])),
        t => Display::Notice(format!("Unsupported message ({t})")),
    }
}

/// Teams' wording: "A added B and C to the chat.", "A removed B from the chat.", "A left the chat."
/// The initiator is listed among the targets when they joined or left themselves.
fn member_notice(m: &Message, name: &dyn Fn(&str) -> Option<String>) -> String {
    let who = |mri: &str| name(mri).unwrap_or_else(|| "Someone".into());
    let initiator = xml_value(&m.content, "initiator").unwrap_or_default();
    let targets: Vec<String> = TARGET.captures_iter(&m.content).map(|c| c[1].to_string()).filter(|t| *t != initiator).map(|t| who(&t)).collect();
    let list = match targets.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    };
    let added = matches!(m.message_type.as_str(), "ThreadActivity/AddMember" | "ThreadActivity/MemberJoined");
    match (added, targets.is_empty()) {
        (true, true) => format!("{} joined the chat.", who(&initiator)),
        (false, true) => format!("{} left the chat.", who(&initiator)),
        (true, false) => format!("{} added {list} to the chat.", who(&initiator)),
        (false, false) => format!("{} removed {list} from the chat.", who(&initiator)),
    }
}

/// Rewrites Teams microdata into plain HTML.
pub fn to_display_html(html: &str) -> String {
    let html = EMOJI_IMG.replace_all(html, |c: &regex::Captures| emoji_text(&c[0]));
    let mention = |c: &regex::Captures| format!(r#"<a href="mention:{}">{}</a>"#, &c[1], &c[2]);
    let html = MENTION.replace_all(&html, mention);
    let html = MENTION_ID_FIRST.replace_all(&html, mention);
    let html = CODE_EDITOR_MARKER.replace_all(&html, "");
    let html = AMS_IMG.replace_all(&html, |c: &regex::Captures| inline_image(&c[0]));
    let html = AMS_VIDEO.replace_all(&html, |c: &regex::Captures| video_tile(&c[0]));
    EDGE_BLANK_PARAS.replace_all(html.trim(), "").trim().to_string()
}

/// Largest box an inline image or image thumbnail is drawn in, like Teams.
pub const IMAGE_BOX: (u32, u32) = (400, 300);

/// `w`×`h` scaled down to fit [`IMAGE_BOX`], keeping the aspect ratio; never scaled up.
pub fn fit_image(w: u32, h: u32) -> (u32, u32) {
    let scale = (IMAGE_BOX.0 as f32 / w as f32).min(IMAGE_BOX.1 as f32 / h as f32).min(1.);
    ((w as f32 * scale).round().max(1.) as u32, (h as f32 * scale).round().max(1.) as u32)
}

/// A pasted (AMS) image: its size fitted to [`IMAGE_BOX`] (the HTML view draws it at `width`,
/// up to the column), and wrapped in an `image:{src}` link so a click opens the viewer.
fn inline_image(tag: &str) -> String {
    let size = |name: &str| IMG_SIZE.captures_iter(tag).find(|c| &c[1] == name).and_then(|c| c[2].parse::<u32>().ok()).filter(|&v| v > 0);
    let mut tag = tag.to_string();
    if let (Some(w), Some(h)) = (size("width"), size("height")) {
        let (w, h) = fit_image(w, h);
        tag = IMG_SIZE.replace_all(&tag, |c: &regex::Captures| format!(r#"{}="{}""#, &c[1], if &c[1] == "width" { w } else { h })).into_owned();
    }
    match SRC.captures(&tag).map(|c| c[1].to_string()) {
        Some(src) => format!(r#"<a href="image:{src}">{tag}</a>"#),
        None => tag,
    }
}

/// A short video (`AMSVideo`): its AMS thumbnail, fitted like an image, and a "▶ Video 0:09"
/// line; both link to the video, which a click opens in the browser.
fn video_tile(tag: &str) -> String {
    let Some(src) = SRC.captures(tag).map(|c| c[1].to_string()) else { return "<p>▶ Video</p>".into() };
    let duration = DURATION.captures(tag).and_then(|c| duration_secs(&c[1])).map(|s| format!(" {}:{:02}", s / 60, s % 60)).unwrap_or_default();
    let thumb = match src.strip_suffix("/views/video") {
        Some(object) if crate::ams::is_ams_url(&src) => {
            let size = |name: &str| IMG_SIZE.captures_iter(tag).find(|c| &c[1] == name).and_then(|c| c[2].parse::<u32>().ok()).filter(|&v| v > 0);
            let (w, h) = fit_image(size("width").unwrap_or(400), size("height").unwrap_or(300));
            format!(r#"<a href="{src}"><img src="{object}/views/thumbnail" width="{w}" height="{h}" alt="Video"></a><br>"#)
        }
        _ => String::new(),
    };
    format!(r#"{thumb}<a href="{src}">▶ Video{duration}</a>"#)
}

/// An inline emoji `<img>` as text: its `alt`, or the emoji for its `itemid` when `alt` is missing.
fn emoji_text(tag: &str) -> String {
    let attr = |re: &Regex| re.captures(tag).map(|c| c[1].to_string()).filter(|v| !v.is_empty());
    attr(&ALT).or_else(|| attr(&ITEMID).map(|key| crate::chat::reaction_emoji(&key))).unwrap_or_default()
}

/// A file attached to a message (`properties.files`).
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub url: String,
    /// Images with an AMS preview are shown inline as thumbnails, other files as links.
    pub image: Option<ImagePreview>,
}

/// An image attachment's AMS preview (`filePreview`): `imgo` is a downscaled JPEG, enough
/// for a thumbnail; `imgpsh_fullsize` is the original.
#[derive(Debug, Clone, PartialEq)]
pub struct ImagePreview {
    /// The file's name, e.g. `Screenshot 2026-11-02 at 17.19.07.png`.
    pub name: String,
    /// The file on SharePoint/OneDrive for "Open in browser" and "Copy link": the sharing
    /// link (`fileInfo.shareUrl`) when there is one, else the file itself (`objectUrl`).
    pub file_url: String,
    pub thumb_url: String,
    pub full_url: String,
    pub width: u32,
    pub height: u32,
}

const IMAGE_TYPES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "tiff"];

/// `properties.files` is a JSON string.
pub fn attachments(m: &Message) -> Vec<Attachment> {
    let Some(files) = m.properties.get("files").and_then(|f| f.as_str()) else { return Vec::new() };
    let Ok(serde_json::Value::Array(files)) = serde_json::from_str(files) else { return Vec::new() };
    files
        .iter()
        .filter_map(|f| {
            let name = f.get("fileName").or_else(|| f.get("title"))?.as_str()?.to_string();
            let url = f.get("objectUrl").or_else(|| f.get("baseUrl"))?.as_str()?.to_string();
            let share = f.pointer("/fileInfo/shareUrl").and_then(|u| u.as_str()).filter(|u| u.starts_with("https://"));
            // `objectUrl` is opened by "Open in browser": never hand a file:// or app scheme to the OS.
            let file_url = share.unwrap_or(if is_safe_link(&url) { &url } else { "" });
            Some(Attachment { image: image_preview(f, &name, file_url), name, url })
        })
        .collect()
}

fn image_preview(file: &serde_json::Value, name: &str, file_url: &str) -> Option<ImagePreview> {
    let ext = file.get("fileType").and_then(|t| t.as_str()).map(str::to_string);
    let ext = ext.or_else(|| name.rsplit_once('.').map(|(_, e)| e.to_string()))?.to_ascii_lowercase();
    if !IMAGE_TYPES.contains(&ext.as_str()) {
        return None;
    }
    let preview = file.get("filePreview")?;
    let thumb_url = preview.get("previewUrl")?.as_str()?.to_string();
    if !crate::ams::is_ams_url(&thumb_url) {
        return None;
    }
    let dim = |k| preview.get(k).and_then(|v| v.as_u64()).map_or(0, |v| v as u32);
    let full_url = match thumb_url.strip_suffix("/views/imgo") {
        Some(object) => format!("{object}/views/imgpsh_fullsize"),
        None => thumb_url.clone(),
    };
    Some(ImagePreview { name: name.to_string(), file_url: file_url.to_string(), full_url, width: dim("previewWidth"), height: dim("previewHeight"), thumb_url })
}

re!(MD_BOLD, r"\*\*([^*\n]+)\*\*");
re!(MD_ITALIC, r"(^|[\s(])_([^_\n]+)_");
re!(MD_INLINE_CODE, r"`([^`\n]+)`");
// Runs on escaped text: `&amp;` may be part of a URL, `&quot;` (an escaped `"`) ends it.
re!(URL, r#"https?://(?:[^\s<>"&]|&amp;)+[^\s<>".,;:!?)\]&]"#);

re!(BARE_LINK, r#"<a href="([^"]+)">([^<]+)</a>"#);

/// Bare autolinks (text = the URL) that `label` names become Teams' message-link anchors:
/// `<a href rel title target>Sender: preview...</a>`, as Teams sends a pasted message link.
/// `label` gets the unescaped URL and returns plain text.
pub fn pretty_message_links(html: &str, label: &dyn Fn(&str) -> Option<String>) -> String {
    BARE_LINK
        .replace_all(html, |c: &regex::Captures| {
            let (href, text) = (&c[1], &c[2]);
            match (href == text).then(|| label(&href.replace("&amp;", "&"))).flatten() {
                Some(l) => format!(r#"<a href="{href}" rel="noreferrer noopener" title="{href}" target="_blank">{}</a>"#, escape(&l)),
                None => c[0].to_string(),
            }
        })
        .into_owned()
}

/// Composer text → Teams message HTML. Supports a small markdown subset:
/// paragraphs (blank line), line breaks, ```code blocks```, `inline code`,
/// **bold**, _italic_ and bare URLs. `@Name` mentions are handled by the caller.
pub fn compose_html(text: &str) -> String {
    let mut html = String::new();
    for (i, part) in text.trim().split("```").enumerate() {
        if i % 2 == 1 {
            // Fenced code block; an optional language tag on the first line is dropped.
            let code = part.split_once('\n').filter(|(lang, _)| !lang.contains(' ')).map(|(_, c)| c).unwrap_or(part);
            html.push_str(&format!("<pre><code>{}</code></pre>", escape(code.trim_end_matches('\n'))));
            continue;
        }
        for para in part.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
            html.push_str(&format!("<p>{}</p>", inline_markdown(para).replace('\n', "<br>")));
        }
    }
    html
}

fn inline_markdown(text: &str) -> String {
    // Code spans first so their content is not formatted further.
    let mut out = String::new();
    let mut last = 0;
    for c in MD_INLINE_CODE.captures_iter(text) {
        let m = c.get(0).unwrap();
        out.push_str(&format_span(&text[last..m.start()]));
        out.push_str(&format!("<code>{}</code>", escape(&c[1])));
        last = m.end();
    }
    out.push_str(&format_span(&text[last..]));
    out
}

fn format_span(text: &str) -> String {
    let s = escape(text);
    let s = MD_BOLD.replace_all(&s, "<b>$1</b>");
    let s = MD_ITALIC.replace_all(&s, "$1<i>$2</i>");
    URL.replace_all(&s, r#"<a href="$0">$0</a>"#).into_owned()
}

re!(QUOTE_BLOCK, r#"(?s)<blockquote\b[^>]*schema\.skype\.com/Reply".*?</blockquote>"#);
re!(IMG, r#"<img\b[^>]*>"#);

/// A message's HTML split for editing: the composer text plus what plain text can't hold.
#[derive(Debug, Default, PartialEq)]
pub struct EditParts {
    /// Mentions as `@Name`, emoji as their character, other formatting dropped.
    pub text: String,
    /// Mention spans in order of appearance: (itemid, plain text).
    pub mentions: Vec<(String, String)>,
    /// Inline image tags (not emoji), unchanged.
    pub images: Vec<String>,
    /// The quoted-reply block, unchanged.
    pub quote: Option<String>,
    /// Teams message links with their own text ("Sender: preview..."), as the URL in `text`:
    /// (text, URL), in order of appearance.
    pub links: Vec<(String, String)>,
}

re!(MESSAGE_LINK, r#"<a\b[^>]*\bhref="(https://[^"]*/l/message/[^"]*)"[^>]*>(.*?)</a>"#);

pub fn edit_parts(html: &str) -> EditParts {
    let mut parts = EditParts::default();
    parts.quote = QUOTE_BLOCK.find(html).map(|m| m.as_str().to_string());
    let html = QUOTE_BLOCK.replace(html, "");
    let html = EMOJI_IMG.replace_all(&html, |c: &regex::Captures| emoji_text(&c[0]));
    let mut mention = |c: &regex::Captures| {
        let text = html_to_plain(&c[2]);
        parts.mentions.push((c[1].to_string(), text.clone()));
        format!("@{}", escape(&text))
    };
    let html = MENTION.replace_all(&html, &mut mention).into_owned();
    let html = MENTION_ID_FIRST.replace_all(&html, &mut mention).into_owned();
    let html = MESSAGE_LINK.replace_all(&html, |c: &regex::Captures| {
        let (href, label) = (c[1].to_string(), html_to_plain(&c[2]));
        let url = href.replace("&amp;", "&");
        if !label.is_empty() && label != url {
            parts.links.push((label, url));
        }
        href
    });
    parts.images = IMG.find_iter(&html).map(|m| m.as_str().to_string()).collect();
    parts.text = html_to_plain(&html);
    parts
}

/// Plain text of message HTML, for editing in the composer (formatting is dropped).
pub fn html_to_plain(html: &str) -> String {
    let html = html.replace("<br>", "\n").replace("<br/>", "\n").replace("</p>", "</p>\n\n");
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    unescape(&out).trim().to_string()
}

re!(ENTITY, r#"&(?:#([0-9]{1,7})|#[xX]([0-9a-fA-F]{1,6})|([a-zA-Z]+));"#);

/// Decodes HTML entities in one pass: numeric (`&#9532;`, `&#x253C;`) and the named ones Teams sends.
// shortcut: only common named entities; others stay as written, add them if one shows up.
fn unescape(s: &str) -> String {
    ENTITY
        .replace_all(s, |c: &regex::Captures| {
            let code = match (c.get(1), c.get(2)) {
                (Some(d), _) => d.as_str().parse().ok(),
                (_, Some(h)) => u32::from_str_radix(h.as_str(), 16).ok(),
                _ => None,
            };
            if let Some(ch) = code.and_then(char::from_u32) {
                return ch.to_string();
            }
            match c.get(3).map(|n| n.as_str()) {
                Some("nbsp") => " ",
                Some("lt") => "<",
                Some("gt") => ">",
                Some("quot") => "\"",
                Some("apos") => "'",
                Some("amp") => "&",
                Some("mdash") => "—",
                Some("ndash") => "–",
                Some("hellip") => "…",
                _ => return c[0].to_string(),
            }
            .to_string()
        })
        .into_owned()
}

re!(BLOCK, r#"(?s)<blockquote\b[^>]*schema\.skype\.com/Reply".*?</blockquote>|<pre\b([^>]*)>(.*?)</pre>"#);
re!(QUOTE_AUTHOR, r#"(?s)<strong\b([^>]*itemprop="mri"[^>]*)>(.*?)</strong>"#);
re!(QUOTE_TIME, r#"<span\b[^>]*itemprop="time"[^>]*>"#);
re!(QUOTE_PREVIEW, r#"(?s)<p\b[^>]*itemprop="preview"[^>]*>(.*?)</p>"#);
re!(CODE_LANGUAGE, r#"\bclass="[^"]*?\blanguage-([\w+#.-]+)"#);
re!(CODE_TOKEN, r#"<span\b[^>]*?class="hljs-([\w-]+)[^>]*>|<span\b[^>]*>|</span>|<br\s*/?>|<[^>]*>|[^<]+"#);

/// Display HTML split into what the HTML view draws and what the app draws itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Html(String),
    /// A quoted reply (`<blockquote itemtype=".../Reply">`), drawn as a card.
    Quote {
        mri: String,
        /// The name in the quote; some clients send a literal "Display Name", so prefer a known name for `mri`.
        name: String,
        /// The quoted message's time (ms), from the `time` span's `itemid`.
        time_ms: Option<i64>,
        text: String,
    },
    /// `<pre>` code: its language (`class="language-scss"`) and lines of (text, highlight.js class) runs.
    Code { language: Option<String>, lines: Vec<Vec<(String, Option<String>)>> },
    /// One item of a numbered list split for its inline code (`split_list`): the HTML view
    /// numbers every list from 1, so the app draws the number and the item's HTML beside it.
    Numbered { number: u32, html: String },
}

pub fn blocks(html: &str) -> Vec<Block> {
    fn push_html(out: &mut Vec<Block>, s: &str) {
        let s = EDGE_BLANK_PARAS.replace_all(s.trim(), "");
        out.extend(flow_chunks(s.trim()).into_iter().filter(|c| !matches!(c, Block::Html(h) if h.trim().is_empty())));
    }
    let mut out = Vec::new();
    let mut last = 0;
    for c in BLOCK.captures_iter(html) {
        let m = c.get(0).unwrap();
        push_html(&mut out, &html[last..m.start()]);
        last = m.end();
        out.push(match c.get(2) {
            Some(code) => Block::Code { language: CODE_LANGUAGE.captures(&c[1]).map(|l| l[1].to_string()), lines: code_lines(code.as_str()) },
            None => quote_block(m.as_str()),
        });
    }
    push_html(&mut out, &html[last..]);
    out
}

re!(TAG, r#"<(/?)([a-zA-Z][\w-]*)[^>]*>"#);

/// `html` cut so no piece holds two "flow" paragraphs (inline code, or an image beside text).
/// The HTML view gives every such paragraph of one document the same element id (it has no
/// source spans), so they share layout state: one drew empty and leaked its bold into the
/// next. Each piece becomes its own view; plain paragraphs stay together.
fn flow_chunks(html: &str) -> Vec<Block> {
    let mut chunks = vec![Block::Html(String::new())];
    let mut has_flow = false;
    for part in top_level(html).into_iter().flat_map(split_list) {
        let Block::Html(part) = part else {
            chunks.extend([part, Block::Html(String::new())]);
            has_flow = false;
            continue;
        };
        let flow = is_flow(&part);
        if flow && has_flow {
            chunks.push(Block::Html(String::new()));
            has_flow = false;
        }
        if let Some(Block::Html(last)) = chunks.last_mut() {
            last.push_str(&part);
        }
        has_flow |= flow;
    }
    chunks
}

/// A clickable image counts too: two in one view share their click state, so only the first opens.
fn is_flow(html: &str) -> bool {
    html.contains("<code") || html.contains(r#"href="image:"#) || (html.contains("<img") && !html_to_plain(html).is_empty())
}

/// Top-level elements of `html`, each with the text before it; the rest goes in a last piece.
fn top_level(html: &str) -> Vec<&str> {
    const VOID: [&str; 6] = ["br", "img", "hr", "input", "meta", "wbr"];
    let (mut out, mut start, mut depth) = (Vec::new(), 0, 0usize);
    for t in TAG.captures_iter(html) {
        if VOID.contains(&t[2].to_ascii_lowercase().as_str()) || t[0].ends_with("/>") {
            continue;
        }
        if t[1].is_empty() {
            depth += 1;
        } else if depth > 0 {
            depth -= 1;
            if depth == 0 {
                let end = t.get(0).unwrap().end();
                out.push(&html[start..end]);
                start = end;
            }
        }
    }
    if start < html.len() {
        out.push(&html[start..]);
    }
    out
}

re!(OL_START, r#"\bstart="(\d+)""#);

/// A list with inline code in several items, as lists that each hold one such item;
/// a numbered one as its items, each with its number.
fn split_list(piece: &str) -> Vec<Block> {
    // A piece carries the text before its element: the "\r\n" Teams puts before `<ol>`.
    let html = piece.trim();
    let open_end = html.find('>').map_or(0, |i| i + 1);
    let tag = &html[..open_end];
    let name = if tag.starts_with("<ul") { "ul" } else if tag.starts_with("<ol") { "ol" } else { "" };
    let close = format!("</{name}>");
    let inner = html.get(open_end..html.len().saturating_sub(close.len()));
    match inner {
        Some(inner) if !name.is_empty() && html.ends_with(&close) && top_level(inner).iter().filter(|i| is_flow(i)).count() > 1 => {
            if name == "ol" {
                let start: u32 = OL_START.captures(tag).and_then(|c| c[1].parse().ok()).unwrap_or(1);
                let items = top_level(inner).into_iter().map(str::trim).filter(|i| i.starts_with("<li"));
                return items
                    .zip(start..)
                    .map(|(item, number)| {
                        let body = item.find('>').map_or("", |i| &item[i + 1..]);
                        Block::Numbered { number, html: body.strip_suffix("</li>").unwrap_or(body).to_string() }
                    })
                    .collect();
            }
            flow_chunks(inner)
                .into_iter()
                .map(|b| match b {
                    Block::Html(items) => Block::Html(format!("{tag}{items}{close}")),
                    b => b,
                })
                .collect()
        }
        _ => vec![Block::Html(piece.to_string())],
    }
}

fn quote_block(html: &str) -> Block {
    let author = QUOTE_AUTHOR.captures(html);
    let itemid = |tag: &str| ITEMID.captures(tag).map(|c| c[1].to_string());
    let text = match QUOTE_PREVIEW.captures(html) {
        Some(p) => html_to_plain(&p[1]),
        None => html_to_plain(&QUOTE_AUTHOR.replace(html, "")),
    };
    Block::Quote {
        mri: author.as_ref().and_then(|a| itemid(&a[1])).unwrap_or_default(),
        name: author.map(|a| html_to_plain(&a[2])).unwrap_or_default(),
        time_ms: QUOTE_TIME.find(html).and_then(|t| itemid(t.as_str())).and_then(|t| t.parse().ok()),
        text,
    }
}

/// `<code>` content as lines of runs; highlight.js spans (Teams sends them) give each run its class.
fn code_lines(html: &str) -> Vec<Vec<(String, Option<String>)>> {
    let mut lines = vec![Vec::new()];
    let mut classes: Vec<Option<String>> = Vec::new();
    for t in CODE_TOKEN.captures_iter(html) {
        let tok = &t[0];
        if let Some(class) = t.get(1) {
            classes.push(Some(class.as_str().to_string()));
        } else if tok.starts_with("<span") {
            classes.push(classes.last().cloned().flatten());
        } else if tok == "</span>" {
            classes.pop();
        } else if tok.starts_with("<br") {
            lines.push(Vec::new());
        } else if !tok.starts_with('<') {
            let class = classes.last().cloned().flatten();
            for (i, part) in unescape(tok).replace('\r', "").split('\n').enumerate() {
                if i > 0 {
                    lines.push(Vec::new());
                }
                let line: &mut Vec<(String, Option<String>)> = lines.last_mut().unwrap();
                match line.last_mut() {
                    Some((text, c)) if *c == class => text.push_str(part),
                    _ if !part.is_empty() => line.push((part.to_string(), class.clone())),
                    _ => {}
                }
            }
        }
    }
    lines
}

/// Teams' label for a code language: "SCSS", "JSON", "Plain text".
pub fn code_language_label(language: &str) -> String {
    // shortcut: no full name table (Teams' says "C#", "JavaScript"); upgrade if a label looks wrong.
    match language {
        "plaintext" => "Plain text".into(),
        l if l.len() <= 4 => l.to_uppercase(),
        l => l[..1].to_uppercase() + &l[1..],
    }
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
    match duration_secs(d) {
        Some(s) if s >= 3600 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        Some(s) if s >= 60 => format!("{}m {}s", s / 60, s % 60),
        Some(s) => format!("{s}s"),
        None => d.to_string(),
    }
}

fn duration_secs(d: &str) -> Option<u64> {
    d.parse::<f64>().map(|s| s as u64).ok().or_else(|| {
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
    })
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Whether a link from message content may be opened: web and mail links only,
/// never `file:`, `smb:` or app URL schemes from untrusted senders.
pub fn is_safe_link(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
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

    /// Jan's two Grafana screenshots with an emoji line between: each clickable image gets its own view.
    #[test]
    fn each_clickable_image_gets_its_own_view() {
        let img = |id: &str, w: u32, h: u32| {
            format!(r#"<p><img src="https://de-prod.asyncgw.teams.microsoft.com/v1/objects/{id}/views/imgo" itemtype="http://schema.skype.com/AMSImage" itemscope="png" width="{w}" height="{h}" alt="Bild"></p>"#)
        };
        let html = to_display_html(&format!(
            r#"<p>it makes more sense:</p>{}<p>the line is yellow and green</p><p>A stack made sense <img itemtype="http://schema.skype.com/Emoji" src="https://statics.teams.cdn.office.net/e/20_f.png" alt="😄" style="width:20px; height:20px"></p>{}<p>&nbsp;</p>"#,
            img("0-a", 2547, 893),
            img("0-b", 1122, 900)
        ));
        let with_image: Vec<_> = blocks(&html)
            .into_iter()
            .filter_map(|b| match b {
                Block::Html(h) => Some(h.matches(r#"href="image:"#).count()),
                _ => None,
            })
            .filter(|&n| n > 0)
            .collect();
        assert_eq!(with_image, vec![1, 1]);
    }

    #[test]
    fn quote_block_sender_and_time() {
        // A real reply from the official client, which sends a literal "Display Name".
        let html = to_display_html(
            r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="1795084142513"><strong itemprop="mri" itemid="8:orgid:e0d2">Display Name</strong><span itemprop="time" itemid="1795084142513"></span><p itemprop="preview">360mb de ram &amp; more</p></blockquote>
<p>ahahahah</p>"#,
        );
        assert_eq!(
            blocks(&html),
            vec![
                Block::Quote { mri: "8:orgid:e0d2".into(), name: "Display Name".into(), time_ms: Some(1795084142513), text: "360mb de ram & more".into() },
                Block::Html("<p>ahahahah</p>".into()),
            ]
        );
    }

    #[test]
    fn code_block_lines_language_and_highlights() {
        let html = to_display_html(
            r#"<p>see</p><p itemtype="http://schema.skype.com/CodeBlockEditor" id="x_c">
&nbsp;</p>
<pre class="language-scss language-was-auto-selected" itemid="c"><code>[870]&nbsp;KPI&nbsp;&lt;kpi<span class="hljs-keyword">@er</span>.com&gt;<br><br>{<br> &nbsp;<span class="hljs-string">&quot;a&quot;</span>:&nbsp;1,<br>&nbsp;</code></pre>
<p></p>
<p>&nbsp;</p>"#,
        );
        let s = |t: &str, c: Option<&str>| (t.to_string(), c.map(str::to_string));
        assert_eq!(
            blocks(&html),
            vec![
                Block::Html("<p>see</p>".into()),
                Block::Code {
                    language: Some("scss".into()),
                    lines: vec![
                        vec![s("[870] KPI <kpi", None), s("@er", Some("keyword")), s(".com>", None)],
                        vec![],
                        vec![s("{", None)],
                        vec![s("  ", None), s("\"a\"", Some("string")), s(": 1,", None)],
                        vec![s(" ", None)],
                    ],
                },
            ]
        );
        assert_eq!(code_language_label("scss"), "SCSS");
        assert_eq!(code_language_label("markdown"), "Markdown");
    }

    /// Live shape (2026-11-19, a group chat), anonymised: the bold + inline code paragraph drew
    /// empty and the list items below it bold, all in one HTML view.
    #[test]
    fn inline_code_paragraphs_get_their_own_views() {
        let html = to_display_html(
            r#"<p>Hey&nbsp;<span itemtype="http://schema.skype.com/Mention" itemscope="" itemid="0">Ann</span>. I looked at the disk use.&nbsp;</p>
<p><strong>TL;DR</strong> lots of files in <code>/tmp</code> we don't need (it dies anyway).</p>
<p>&nbsp;</p>
<ul>
<li>Short term : restart it and <code>docker system prune</code> so it shrinks.</li><li>Long term : ask them to delete the files in /tmp</li></ul>
<p>&nbsp;</p>
<p>more here : <a href="https://example.com/x" rel="noreferrer noopener" target="_blank">Alarms</a></p>"#,
        );
        let chunks: Vec<String> = blocks(&html).into_iter().map(|b| match b {
            Block::Html(h) => h,
            b => panic!("{b:?}"),
        }).collect();
        assert_eq!(chunks.len(), 2, "{chunks:#?}");
        assert!(chunks[0].contains("<strong>TL;DR</strong>") && chunks[0].ends_with("<p>&nbsp;</p>"), "{}", chunks[0]);
        assert!(chunks[1].trim_start().starts_with("<ul>") && !chunks[1].contains("<strong>"), "{}", chunks[1]);
        // Nothing dropped: the pieces are the whole message, in order.
        assert_eq!(chunks.concat(), html);
    }

    #[test]
    fn list_with_code_in_several_items_is_split() {
        let html = "<p>see <code>a</code></p><ul><li><code>b</code> one</li><li>two</li><li><code>c</code> three</li></ul><p>end</p>";
        let chunks: Vec<_> = blocks(html).into_iter().map(|b| if let Block::Html(h) = b { h } else { panic!() }).collect();
        assert_eq!(
            chunks,
            [
                "<p>see <code>a</code></p>",
                "<ul><li><code>b</code> one</li><li>two</li></ul>",
                "<ul><li><code>c</code> three</li></ul><p>end</p>"
            ]
        );
        // Plain paragraphs and image-only paragraphs stay in one view.
        let plain = r#"<p>a</p><p><a href="image:x"><img src="x"></a></p><p><b>b</b></p>"#;
        assert_eq!(blocks(plain), [Block::Html(plain.into())]);
    }

    /// A numbered list split for its inline code keeps counting (it restarted at 1 before).
    #[test]
    fn split_numbered_list_keeps_its_numbers() {
        let html = r#"<ol start="2"><li><code>a</code> one</li><li>two</li>
<li><code>b</code> three</li></ol><p>end</p>"#;
        let num = |number, html: &str| Block::Numbered { number, html: html.into() };
        assert_eq!(
            blocks(html),
            [num(2, "<code>a</code> one"), num(3, "two"), num(4, "<code>b</code> three"), Block::Html("<p>end</p>".into())]
        );
        // One code item: the list stays whole, in the HTML view.
        let one = "<ol><li><code>a</code></li><li>b</li></ol>";
        assert_eq!(blocks(one), [Block::Html(one.into())]);
        // DevOps Chat (2026-11-19), anonymised: Teams puts "\r\n" before the list, which hid it.
        let live = "<p>pair:</p>\r\n<ol>\r\n<li><code><strong>a</strong></code> x</li><li><code>b</code> y</li></ol>";
        assert_eq!(
            blocks(live),
            [Block::Html("<p>pair:</p>".into()), num(1, "<code><strong>a</strong></code> x"), num(2, "<code>b</code> y")]
        );
    }

    #[test]
    fn ams_video_becomes_a_tile() {
        let obj = "https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-wcde-d3-abc";
        // Live shape (2026-11-19), anonymised.
        let html = format!(
            "<p>\n <video src=\"{obj}/views/video\" itemscope=\"\" itemtype=\"http://schema.skype.com/AMSVideo\" width=\"720\" height=\"1280\" data-duration=\"PT9S\" alt=\"Media\">\n</video> </p>"
        );
        assert_eq!(
            to_display_html(&html),
            format!(
                r#"<p>
 <a href="{obj}/views/video"><img src="{obj}/views/thumbnail" width="169" height="300" alt="Video"></a><br><a href="{obj}/views/video">▶ Video 0:09</a> </p>"#
            )
        );
        // Off AMS: no thumbnail is fetched, the link stays.
        let other = r#"<video src="https://evil.example/v/views/video" itemtype="http://schema.skype.com/AMSVideo"></video>"#;
        assert_eq!(to_display_html(other), r#"<a href="https://evil.example/v/views/video">▶ Video</a>"#);
    }

    /// INFOSEC chat (2026-11-19), a RouterOS code block: box drawing came as numeric entities.
    #[test]
    fn code_block_entities_decoded() {
        let lines = code_lines("&#9532;&#x2500;&#X2502; a &amp;lt; b&nbsp;&lt;c&gt; &bogus;");
        assert_eq!(lines, [vec![("┼─│ a &lt; b <c> &bogus;".to_string(), None)]]);
    }

    #[test]
    fn composed_code_block_splits_newlines() {
        let Block::Code { language, lines } = &blocks(&compose_html("```\nls\n\n  cd x\n```"))[0] else { panic!() };
        assert_eq!(*language, None);
        let text: Vec<String> = lines.iter().map(|l| l.iter().map(|(t, _)| t.as_str()).collect()).collect();
        assert_eq!(text, ["ls", "", "  cd x"]);
    }

    #[test]
    fn code_editor_marker_dropped() {
        let html = "<p itemtype=\"http://schema.skype.com/CodeBlockEditor\" id=\"x\">\n&nbsp;</p>\n<pre class=\"language-plaintext\"><code>ls -la</code></pre>";
        assert_eq!(to_display_html(html), "<pre class=\"language-plaintext\"><code>ls -la</code></pre>");
    }

    #[test]
    fn ams_image_fitted_and_clickable() {
        let src = "https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-nde-d1-abc/views/imgo";
        // Live shape (2026-11-19, a pasted terminal screenshot), anonymised.
        let html = format!(r#"<p><img src="{src}" itemtype="http://schema.skype.com/AMSImage" itemscope="png" width="1836" height="972" alt="image"></p>"#);
        let out = format!(r#"<p><a href="image:{src}"><img src="{src}" itemtype="http://schema.skype.com/AMSImage" itemscope="png" width="400" height="212" alt="image"></a></p>"#);
        assert_eq!(to_display_html(&html), out);
        // Small images keep their size.
        let small = format!(r#"<img src="{src}" itemtype="http://schema.skype.com/AMSImage" width="120" height="40">"#);
        assert_eq!(to_display_html(&small), format!(r#"<a href="image:{src}">{small}</a>"#));
    }

    #[test]
    fn images_fit_the_same_box() {
        assert_eq!(fit_image(1836, 972), (400, 212));
        assert_eq!(fit_image(796, 452), (400, 227));
        assert_eq!(fit_image(1000, 2000), (150, 300));
        assert_eq!(fit_image(1776, 98), (400, 22));
        assert_eq!(fit_image(100, 50), (100, 50));
    }

    fn msg(t: &str, content: &str) -> Message {
        Message { message_type: t.into(), content: content.into(), ..Default::default() }
    }

    /// A meeting chat agenda (2026-11-19, anonymised, as the chat service returns it): plain
    /// paragraphs and nested lists come out unstyled. The yellow seen on "Rough Agenda" was
    /// the search-hit marking (opened via `jump:`), not the message.
    #[test]
    fn agenda_has_no_highlight() {
        let content = "<p>Hey team,&nbsp;</p>\n<p>&nbsp;</p>\n<p>Rough Agenda:&nbsp;</p>\n<ul>\n<li>Item one</li><li>Still outstanding:&nbsp;\n<ul>\n<li>Nested item&nbsp;</li></ul>\n</li></ul>";
        let Display::Html(html) = display(&msg("RichText/Html", content), &|_| None) else { panic!("not html") };
        assert!(html.contains("Rough Agenda:"));
        for styled in ["<mark", "background", "style="] {
            assert!(!html.contains(styled), "{styled} in {html}");
        }
    }

    #[test]
    fn notices() {
        let call = "<partlist alt=\"\"></partlist><ended/><duration>754.2</duration>";
        assert_eq!(display(&msg("Event/Call", call), &|_| None), Display::Notice("Call ended · 12m 34s".into()));
        let meeting = "<meetingDetails><meetingType>x</meetingType></meetingDetails><callEventType>callStarted</callEventType>";
        assert_eq!(display(&msg("Event/Call", meeting), &|_| None), Display::Notice("Meeting started".into()));
        let topic = "<topicupdate><eventtime>1</eventtime><initiator>8:orgid:a</initiator><value>New name</value></topicupdate>";
        assert_eq!(display(&msg("ThreadActivity/TopicUpdate", topic), &|_| None), Display::Notice("Someone changed the group name to New name.".into()));
        assert_eq!(display(&msg("Text", "a<b\nc"), &|_| None), Display::Html("<p>a&lt;b<br>c</p>".into()));
    }

    /// Live shapes (2026-11-19, a new group chat), anonymised.
    #[test]
    fn member_events_use_names() {
        let names = |mri: &str| match mri {
            "8:orgid:aaaa" => Some("Ann Lee".to_string()),
            "8:orgid:bbbb" => Some("Bob Ray".to_string()),
            "8:orgid:cccc" => Some("Cat Sun".to_string()),
            _ => None,
        };
        let t = |id: &str| format!("<target>{id}</target><detailedtargetinfo><id>{id}</id></detailedtargetinfo>");
        let created = format!(
            "<addmember><eventtime>1</eventtime><initiator>8:orgid:aaaa</initiator><rosterVersion>1</rosterVersion>{}{}{}</addmember>",
            t("8:orgid:aaaa"),
            t("8:orgid:bbbb"),
            t("8:orgid:cccc")
        );
        let notice = |kind, content: &str| display(&msg(kind, content), &names);
        assert_eq!(notice("ThreadActivity/AddMember", &created), Display::Notice("Ann Lee added Bob Ray and Cat Sun to the chat.".into()));
        let three = format!("<addmember><initiator>8:orgid:aaaa</initiator>{}{}{}</addmember>", t("8:orgid:bbbb"), t("8:orgid:cccc"), t("8:orgid:zzzz"));
        assert_eq!(notice("ThreadActivity/AddMember", &three), Display::Notice("Ann Lee added Bob Ray, Cat Sun and Someone to the chat.".into()));
        let left = format!("<deletemember><initiator>8:orgid:bbbb</initiator>{}</deletemember>", t("8:orgid:bbbb"));
        assert_eq!(notice("ThreadActivity/DeleteMember", &left), Display::Notice("Bob Ray left the chat.".into()));
        let removed = format!("<deletemember><initiator>8:orgid:aaaa</initiator>{}</deletemember>", t("8:orgid:cccc"));
        assert_eq!(notice("ThreadActivity/DeleteMember", &removed), Display::Notice("Ann Lee removed Cat Sun from the chat.".into()));
        let topic = "<topicupdate><eventtime>1</eventtime><initiator>8:orgid:aaaa</initiator><value>Threat Intel</value></topicupdate>";
        assert_eq!(notice("ThreadActivity/TopicUpdate", topic), Display::Notice("Ann Lee changed the group name to Threat Intel.".into()));
    }

    #[test]
    fn edge_blank_paragraphs_trimmed() {
        let html = "<p>&nbsp;</p>\n<img src=\"https://media.giphy.com/x.gif\" alt=\"gif\">\n<p>&nbsp;</p>";
        assert_eq!(to_display_html(html), "<img src=\"https://media.giphy.com/x.gif\" alt=\"gif\">");
        assert_eq!(to_display_html("<p>a</p><p>&nbsp;</p><p>b</p>"), "<p>a</p><p>&nbsp;</p><p>b</p>");
    }

    #[test]
    fn subject_and_attachments() {
        let mut m = msg("RichText/Html", "");
        m.properties = serde_json::json!({
            "subject": "Big <news>",
            "files": r#"[{"fileName":"plan.pdf","objectUrl":"https://x.sharepoint.com/plan.pdf"}]"#
        });
        assert_eq!(
            display(&m, &|_| None),
            Display::Html(r#"<h3>Big &lt;news&gt;</h3><p>📎 <a href="https://x.sharepoint.com/plan.pdf">plan.pdf</a></p>"#.into())
        );
    }

    #[test]
    fn emoji_without_alt_uses_its_key() {
        let html = r#"<p>go <img itemscope itemtype="http://schema.skype.com/Emoji" itemid="launch" src="x"></p>"#;
        assert_eq!(to_display_html(html), "<p>go 🚀</p>");
    }

    #[test]
    fn image_attachments_are_previews() {
        let mut m = msg("RichText/Html", "<p>look</p>");
        let ams = "https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-nde-d4-abc";
        let files = serde_json::json!([
            {"fileName": "Screenshot 1.png", "fileType": "png", "objectUrl": "https://x.sharepoint.com/s1.png",
             "fileInfo": {"shareUrl": "https://x-my.sharepoint.com/:i:/g/personal/me/abc"},
             "filePreview": {"previewUrl": format!("{ams}/views/imgo"), "previewWidth": 5084, "previewHeight": 2592}},
            {"fileName": "photo.JPG", "objectUrl": "https://x.sharepoint.com/p.jpg"},
            {"fileName": "plan.pdf", "fileType": "pdf", "objectUrl": "https://x.sharepoint.com/plan.pdf",
             "filePreview": {"previewUrl": format!("{ams}/views/imgo")}},
            {"fileName": "evil.png", "objectUrl": "https://x.sharepoint.com/e.png",
             "filePreview": {"previewUrl": "https://evil.example/views/imgo"}}
        ]);
        m.properties = serde_json::json!({ "files": files.to_string() });
        let a = attachments(&m);
        assert_eq!(
            a[0].image,
            Some(ImagePreview {
                name: "Screenshot 1.png".into(),
                file_url: "https://x-my.sharepoint.com/:i:/g/personal/me/abc".into(),
                thumb_url: format!("{ams}/views/imgo"),
                full_url: format!("{ams}/views/imgpsh_fullsize"),
                width: 5084,
                height: 2592
            })
        );
        // No preview, not an image, or a preview off AMS: shown as a link.
        assert!(a[1..].iter().all(|f| f.image.is_none()), "{a:?}");
        let Display::Html(html) = display(&m, &|_| None) else { panic!() };
        assert!(!html.contains("Screenshot 1.png") && html.contains("photo.JPG") && html.contains("plan.pdf"), "{html}");
    }

    #[test]
    fn image_file_url_without_share_link_is_the_file() {
        let mut m = msg("RichText/Html", "");
        let preview = serde_json::json!({"previewUrl": "https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo"});
        let files = serde_json::json!([
            {"fileName": "a.png", "objectUrl": "https://x.sharepoint.com/a.png", "filePreview": preview},
            {"fileName": "b.png", "objectUrl": "https://x.sharepoint.com/b.png", "fileInfo": {"shareUrl": "javascript:alert(1)"}, "filePreview": preview}
        ]);
        m.properties = serde_json::json!({ "files": files.to_string() });
        let urls: Vec<_> = attachments(&m).into_iter().filter_map(|a| a.image).map(|i| i.file_url).collect();
        assert_eq!(urls, ["https://x.sharepoint.com/a.png", "https://x.sharepoint.com/b.png"]);
    }

    #[test]
    fn image_file_url_never_unsafe_scheme() {
        let mut m = msg("RichText/Html", "");
        let preview = serde_json::json!({"previewUrl": "https://de-prod.asyncgw.teams.microsoft.com/v1/objects/0-x/views/imgo"});
        let files = serde_json::json!([
            {"fileName": "a.png", "objectUrl": "file:///System/Applications/Calculator.app", "filePreview": preview},
            {"fileName": "b.png", "objectUrl": "x-apple.systempreferences:com.apple.preference.security", "filePreview": preview},
            {"fileName": "c.png", "baseUrl": "smb://x.invalid/s", "filePreview": preview}
        ]);
        m.properties = serde_json::json!({ "files": files.to_string() });
        let urls: Vec<_> = attachments(&m).into_iter().filter_map(|a| a.image).map(|i| i.file_url).collect();
        assert_eq!(urls, ["", "", ""]);
    }

    #[test]
    fn compose_markdown_subset() {
        assert_eq!(compose_html("hello"), "<p>hello</p>");
        assert_eq!(compose_html("a\nb\n\nc"), "<p>a<br>b</p><p>c</p>");
        assert_eq!(compose_html("**bold** and _it_ <x>"), "<p><b>bold</b> and <i>it</i> &lt;x&gt;</p>");
        assert_eq!(compose_html("run `ls **x**` now"), "<p>run <code>ls **x**</code> now</p>");
        let link = |u: &str| (u == "https://t/l/message/1?a=1&b=2").then(|| "Ann: hi <you>".to_string());
        assert_eq!(
            pretty_message_links(&compose_html("see https://t/l/message/1?a=1&b=2 and https://x/y"), &link),
            r#"<p>see <a href="https://t/l/message/1?a=1&amp;b=2" rel="noreferrer noopener" title="https://t/l/message/1?a=1&amp;b=2" target="_blank">Ann: hi &lt;you&gt;</a> and <a href="https://x/y">https://x/y</a></p>"#
        );
        // An anchor with its own text (e.g. Teams' already pretty one) is left alone.
        let named = r#"<a href="https://t/l/message/1?a=1&amp;b=2">here</a>"#;
        assert_eq!(pretty_message_links(named, &link), named);
        assert_eq!(compose_html("see https://a.b/c?d=1."), r#"<p>see <a href="https://a.b/c?d=1">https://a.b/c?d=1</a>.</p>"#);
        assert_eq!(compose_html("x\n```sh\nls -la\n```\ny"), "<p>x</p><pre><code>ls -la</code></pre><p>y</p>");
        assert_eq!(compose_html("snake_case_name stays"), "<p>snake_case_name stays</p>");
    }

    #[test]
    fn quotes_escaped_and_end_urls() {
        let mut m = msg("RichText/Html", "");
        m.properties = serde_json::json!({"files": r#"[{"fileName":"a","objectUrl":"https://x/\" onclick=\"y"}]"#});
        assert_eq!(display(&m, &|_| None), Display::Html(r#"<p>📎 <a href="https://x/&quot; onclick=&quot;y">a</a></p>"#.into()));
        assert_eq!(compose_html(r#"see "https://a.b/c?d=1&e=2""#), r#"<p>see &quot;<a href="https://a.b/c?d=1&amp;e=2">https://a.b/c?d=1&amp;e=2</a>&quot;</p>"#);
    }

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(is_safe_link("https://teams.microsoft.com/l/chat/x"));
        assert!(is_safe_link("http://example.com"));
        assert!(is_safe_link("mailto:a@b.c"));
        assert!(!is_safe_link("file:///System/Applications/Calculator.app"));
        assert!(!is_safe_link("smb://attacker/share"));
        assert!(!is_safe_link("vscode://x"));
        assert!(!is_safe_link("javascript:alert(1)"));
    }

    #[test]
    fn edit_parts_keep_mentions_emoji_images_quote() {
        let html = concat!(
            r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="17"><strong itemprop="mri" itemid="8:orgid:b">Bob</strong><p itemprop="preview">q</p></blockquote>"#,
            r#"<p>Hi <span itemtype="http://schema.skype.com/Mention" itemscope itemid="0">Jane &amp; Co</span> "#,
            r#"<img itemscope itemtype="http://schema.skype.com/Emoji" itemid="smile" src="x" alt="🙂"></p>"#,
            r#"<p><img src="https://eu-api.asm.skype.com/v1/objects/0-x/views/imgo" itemtype="http://schema.skype.com/AMSImage" id="0-x"></p>"#,
        );
        let parts = edit_parts(html);
        assert_eq!(parts.text, "Hi @Jane & Co 🙂");
        assert_eq!(parts.mentions, vec![("0".to_string(), "Jane & Co".to_string())]);
        assert_eq!(parts.images.len(), 1);
        assert!(parts.images[0].contains("AMSImage"));
        assert!(parts.quote.as_deref().is_some_and(|q| q.starts_with("<blockquote") && q.contains("8:orgid:b")));
        // A Teams message link (as Teams sends it) edits as its URL, its text kept aside.
        let url = "https://teams.microsoft.com/l/message/19:c@thread.tacv2/5?tenantId=t&amp;groupId=g";
        let html = format!(r#"<p>see <a href="{url}" rel="noreferrer noopener" title="{url}" target="_blank">Ann: a &lt; b</a> now</p>"#);
        let parts = edit_parts(&html);
        let plain = url.replace("&amp;", "&");
        assert_eq!(parts.text, format!("see {plain} now"));
        assert_eq!(parts.links, vec![("Ann: a < b".to_string(), plain)]);
    }

    #[test]
    fn plain_from_html() {
        assert_eq!(html_to_plain("<p>a&amp;b<br>c</p><p>d</p>"), "a&b\nc\n\nd");
    }

    #[test]
    fn duration_formats() {
        assert_eq!(format_duration("PT1H2M3S"), "1h 2m");
        assert_eq!(format_duration("45"), "45s");
    }
}
