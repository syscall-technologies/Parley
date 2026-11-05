//! Cards in messages (bots, apps, connectors, link previews) → one element tree for the UI.
//!
//! Two places carry them:
//! - `RichText/Media_Card` messages: `<Swift b64="…">` in the content, base64 of a Bot
//!   Framework activity whose `attachments` are `{contentType, content}`.
//! - `properties.cards` (a JSON string) on ordinary messages: link previews (Jira,
//!   Confluence, YouTube), each `{appName, contentType, content}`.
//!
//! The common subset of Adaptive Cards 1.x is kept; hero and thumbnail cards and Office 365
//! connector cards (`MessageCard`) are mapped onto the same elements. Unknown elements are
//! skipped; a card with nothing we can show is dropped.

use std::sync::LazyLock;

use base64::Engine;
use regex::Regex;
use serde_json::Value;

use crate::chat::Message;

static SWIFT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<Swift\b[^>]*\bb64="([^"]*)""#).unwrap());

const ADAPTIVE: &str = "application/vnd.microsoft.card.adaptive";
const HERO: &str = "application/vnd.microsoft.card.hero";
const THUMBNAIL: &str = "application/vnd.microsoft.card.thumbnail";
const O365: &str = "application/vnd.microsoft.teams.card.o365connector";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Card {
    pub body: Vec<Item>,
    /// The card's own actions, as a row of buttons under the body.
    pub actions: Vec<Action>,
}

/// An element with the spacing above it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub element: Element,
    pub spacing: Spacing,
    /// A line above the element.
    pub separator: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Text(Text),
    /// RichTextBlock: inline runs in one paragraph.
    RichText { runs: Vec<Run>, align: Align },
    Image(Image),
    ImageSet { images: Vec<Image>, size: ImageSize },
    Container { items: Vec<Item>, style: Style, url: Option<String> },
    Columns(Vec<Column>),
    Facts(Vec<(String, String)>),
    Actions(Vec<Action>),
}

/// TextBlock. `text` is the Adaptive Cards markdown subset (see [`markdown`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Text {
    pub text: String,
    pub size: Size,
    pub bold: bool,
    pub color: Color,
    pub subtle: bool,
    pub wrap: bool,
    pub max_lines: Option<usize>,
    pub align: Align,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Run {
    pub text: String,
    pub size: Size,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub color: Color,
    pub subtle: bool,
    /// `selectAction` Action.OpenUrl.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Image {
    pub url: String,
    pub size: ImageSize,
    /// Explicit `width`/`height` in px (they win over `size`).
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// `style: person`: cropped to a circle.
    pub person: bool,
    pub alt: String,
    pub align: Align,
    pub url_action: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub width: Width,
    pub items: Vec<Item>,
    pub center: bool,
    pub bottom: bool,
    pub spacing: Spacing,
    pub separator: bool,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Width {
    Auto,
    Stretch,
    /// A share of the space left after auto and px columns.
    Weight(f32),
    Px(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub title: String,
    /// Action.OpenUrl (and connector OpenUri): opens in the browser. Every other action
    /// (Submit, Execute, ShowCard, ToggleVisibility, HttpPOST…) talks to the bot: `None`.
    pub url: Option<String>,
    /// `style: positive` (the primary button).
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Size {
    Small,
    #[default]
    Default,
    Medium,
    Large,
    ExtraLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Color {
    #[default]
    Default,
    Dark,
    Light,
    Accent,
    Good,
    Warning,
    Attention,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum ImageSize {
    #[default]
    Auto,
    Stretch,
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Spacing {
    None,
    Small,
    #[default]
    Default,
    Medium,
    Large,
    ExtraLarge,
}

/// Container styles (a tinted background).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Style {
    #[default]
    Default,
    Emphasis,
    Accent,
    Good,
    Warning,
    Attention,
}

/// The cards of a message: its Swift attachments, then its `properties.cards`.
pub fn cards(m: &Message) -> Vec<Card> {
    let mut out = Vec::new();
    if let Some(b64) = SWIFT.captures(&m.content).map(|c| c[1].to_string())
        && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
        && let Ok(activity) = serde_json::from_slice::<Value>(&bytes)
    {
        out.extend(list(&activity["attachments"]).iter().filter_map(attachment));
    }
    let props = match m.properties.get("cards") {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    out.extend(list(&props).iter().filter_map(attachment));
    out
}

/// One `{contentType, content}` attachment. Link previews may leave out the content type.
pub fn attachment(a: &Value) -> Option<Card> {
    let content = &a["content"];
    let card = match a["contentType"].as_str() {
        Some(ADAPTIVE) => adaptive(content),
        Some(HERO) => hero(content, false),
        Some(THUMBNAIL) => hero(content, true),
        Some(O365) => connector(content),
        None if content["type"] == "AdaptiveCard" => adaptive(content),
        None if content["@type"] == "MessageCard" => connector(content),
        _ => return None,
    };
    (!card.body.is_empty() || !card.actions.is_empty()).then_some(card)
}

fn adaptive(card: &Value) -> Card {
    Card { body: items(&card["body"]), actions: actions(&card["actions"]) }
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// Enum values are case-insensitive (`"Bolder"`, `"bolder"`).
fn is(v: &Value, key: &str, want: &str) -> bool {
    s(v, key).eq_ignore_ascii_case(want)
}

fn items(v: &Value) -> Vec<Item> {
    list(v).iter().filter_map(item).collect()
}

fn item(v: &Value) -> Option<Item> {
    if v["isVisible"] == false {
        return None;
    }
    let element = match s(v, "type") {
        "TextBlock" => Element::Text(text(v)),
        "RichTextBlock" => Element::RichText { runs: list(&v["inlines"]).iter().filter_map(run).collect(), align: align(v) },
        "Image" => Element::Image(image(v)?),
        "ImageSet" => Element::ImageSet { images: list(&v["images"]).iter().filter_map(image).collect(), size: image_size(v) },
        "Container" => Element::Container { items: items(&v["items"]), style: style(v), url: open_url(&v["selectAction"]) },
        "ColumnSet" => Element::Columns(list(&v["columns"]).iter().map(column).collect()),
        "FactSet" => Element::Facts(list(&v["facts"]).iter().map(|f| (s(f, "title").to_string(), s(f, "value").to_string())).collect()),
        "ActionSet" => Element::Actions(actions(&v["actions"])),
        _ => return None,
    };
    Some(Item { element, spacing: spacing(v), separator: v["separator"] == true })
}

fn text(v: &Value) -> Text {
    Text {
        text: s(v, "text").to_string(),
        size: size(v),
        bold: is(v, "weight", "bolder"),
        color: color(v),
        subtle: v["isSubtle"] == true,
        wrap: v["wrap"] == true,
        max_lines: v["maxLines"].as_u64().filter(|&n| n > 0).map(|n| n as usize),
        align: align(v),
    }
}

fn run(v: &Value) -> Option<Run> {
    // Inlines are TextRuns or bare strings.
    if let Some(text) = v.as_str() {
        return Some(Run { text: text.to_string(), ..Default::default() });
    }
    (s(v, "type") == "TextRun").then(|| Run {
        text: s(v, "text").to_string(),
        size: size(v),
        bold: is(v, "weight", "bolder"),
        italic: v["italic"] == true,
        strike: v["strikethrough"] == true,
        color: color(v),
        subtle: v["isSubtle"] == true,
        url: open_url(&v["selectAction"]),
    })
}

fn image(v: &Value) -> Option<Image> {
    let url = s(v, "url");
    if !url.starts_with("https://") {
        return None;
    }
    Some(Image {
        url: url.to_string(),
        size: image_size(v),
        width: pixels(&v["width"]),
        height: pixels(&v["height"]),
        person: is(v, "style", "person"),
        alt: s(v, "altText").to_string(),
        align: align(v),
        url_action: open_url(&v["selectAction"]),
    })
}

fn column(v: &Value) -> Column {
    let width = match &v["width"] {
        Value::Number(n) => Width::Weight(n.as_f64().unwrap_or(1.) as f32),
        Value::String(w) if w.eq_ignore_ascii_case("auto") => Width::Auto,
        Value::String(w) => match (pixels(&v["width"]), w.parse::<f32>()) {
            (Some(px), _) => Width::Px(px),
            (None, Ok(n)) => Width::Weight(n),
            _ => Width::Stretch,
        },
        _ => Width::Stretch,
    };
    Column {
        width,
        items: items(&v["items"]),
        center: is(v, "verticalContentAlignment", "center"),
        bottom: is(v, "verticalContentAlignment", "bottom"),
        spacing: spacing(v),
        separator: v["separator"] == true,
        url: open_url(&v["selectAction"]),
    }
}

fn actions(v: &Value) -> Vec<Action> {
    list(v)
        .iter()
        .filter_map(|a| {
            let title = s(a, "title").to_string();
            (!title.is_empty()).then(|| Action { url: open_url(a), title, primary: is(a, "style", "positive") })
        })
        .collect()
}

/// The URL of an Action.OpenUrl (http(s) only).
fn open_url(a: &Value) -> Option<String> {
    (s(a, "type") == "Action.OpenUrl").then(|| s(a, "url")).filter(|u| is_web(u)).map(str::to_string)
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// `"30px"` → 30. Other values (`auto`, `stretch`) are not sizes.
fn pixels(v: &Value) -> Option<f32> {
    v.as_str()?.strip_suffix("px")?.trim().parse().ok().filter(|&px: &f32| px > 0.)
}

fn size(v: &Value) -> Size {
    match s(v, "size").to_ascii_lowercase().as_str() {
        "small" => Size::Small,
        "medium" => Size::Medium,
        "large" => Size::Large,
        "extralarge" => Size::ExtraLarge,
        _ => Size::Default,
    }
}

fn color(v: &Value) -> Color {
    match s(v, "color").to_ascii_lowercase().as_str() {
        "dark" => Color::Dark,
        "light" => Color::Light,
        "accent" => Color::Accent,
        "good" => Color::Good,
        "warning" => Color::Warning,
        "attention" => Color::Attention,
        _ => Color::Default,
    }
}

fn align(v: &Value) -> Align {
    match s(v, "horizontalAlignment").to_ascii_lowercase().as_str() {
        "center" => Align::Center,
        "right" => Align::Right,
        _ => Align::Left,
    }
}

fn image_size(v: &Value) -> ImageSize {
    match s(v, if v["type"] == "ImageSet" { "imageSize" } else { "size" }).to_ascii_lowercase().as_str() {
        "stretch" => ImageSize::Stretch,
        "small" => ImageSize::Small,
        "medium" => ImageSize::Medium,
        "large" => ImageSize::Large,
        _ => ImageSize::Auto,
    }
}

fn spacing(v: &Value) -> Spacing {
    match s(v, "spacing").to_ascii_lowercase().as_str() {
        "none" => Spacing::None,
        "small" => Spacing::Small,
        "medium" => Spacing::Medium,
        "large" => Spacing::Large,
        "extralarge" => Spacing::ExtraLarge,
        _ => Spacing::Default,
    }
}

fn style(v: &Value) -> Style {
    match s(v, "style").to_ascii_lowercase().as_str() {
        "emphasis" => Style::Emphasis,
        "accent" => Style::Accent,
        "good" => Style::Good,
        "warning" => Style::Warning,
        "attention" => Style::Attention,
        _ => Style::Default,
    }
}

fn text_item(text: &str, size: Size, bold: bool, subtle: bool, spacing: Spacing) -> Option<Item> {
    (!text.trim().is_empty()).then(|| Item {
        element: Element::Text(Text { text: text.to_string(), size, bold, subtle, wrap: true, ..Default::default() }),
        spacing,
        separator: false,
    })
}

fn plain(element: Element) -> Item {
    Item { element, spacing: Spacing::Default, separator: false }
}

/// Hero card: title, subtitle, text, images, buttons. A thumbnail card puts its image left of the text.
fn hero(v: &Value, thumbnail: bool) -> Card {
    let texts: Vec<Item> = [
        text_item(s(v, "title"), Size::Medium, true, false, Spacing::None),
        text_item(s(v, "subtitle"), Size::Default, false, true, Spacing::Small),
        text_item(s(v, "text"), Size::Default, false, false, Spacing::Small),
    ]
    .into_iter()
    .flatten()
    .collect();
    let tap = bf_url(&v["tap"]);
    let images: Vec<Image> = list(&v["images"])
        .iter()
        .filter(|i| is_web(s(i, "url")))
        .map(|i| Image {
            url: s(i, "url").to_string(),
            size: if thumbnail { ImageSize::Medium } else { ImageSize::Stretch },
            alt: s(i, "alt").to_string(),
            url_action: bf_url(&i["tap"]).or_else(|| tap.clone()),
            ..Default::default()
        })
        .collect();
    let actions = list(&v["buttons"])
        .iter()
        .filter_map(|b| {
            let title = s(b, "title").to_string();
            (!title.is_empty()).then(|| Action { url: bf_url(b), title, primary: false })
        })
        .collect();
    let body = match (thumbnail, images.first()) {
        (true, Some(image)) => vec![plain(Element::Columns(vec![
            Column { width: Width::Auto, items: vec![plain(Element::Image(image.clone()))], center: false, bottom: false, spacing: Spacing::None, separator: false, url: None },
            Column { width: Width::Stretch, items: texts, center: false, bottom: false, spacing: Spacing::Default, separator: false, url: tap },
        ]))],
        _ => images.into_iter().map(|i| plain(Element::Image(i))).chain(texts).collect(),
    };
    Card { body, actions }
}

/// A Bot Framework card action's URL (`openUrl`).
fn bf_url(a: &Value) -> Option<String> {
    is(a, "type", "openUrl").then(|| s(a, "value")).filter(|u| is_web(u)).map(str::to_string)
}

/// Office 365 connector card (`MessageCard`): title, text, sections (activity header, facts,
/// images, text) and `potentialAction` (OpenUri opens; ActionCard and HttpPOST need Teams).
fn connector(v: &Value) -> Card {
    let mut body: Vec<Item> = [
        text_item(s(v, "title"), Size::Medium, true, false, Spacing::None),
        text_item(s(v, "text"), Size::Default, false, false, Spacing::Small),
    ]
    .into_iter()
    .flatten()
    .collect();
    for section in list(&v["sections"]) {
        let mut items = Vec::new();
        items.extend(text_item(s(section, "title"), Size::Default, true, false, Spacing::None));
        let activity: Vec<Item> = [
            text_item(s(section, "activityTitle"), Size::Default, true, false, Spacing::None),
            text_item(s(section, "activitySubtitle"), Size::Small, false, true, Spacing::None),
            text_item(s(section, "activityText"), Size::Default, false, false, Spacing::Small),
        ]
        .into_iter()
        .flatten()
        .collect();
        let picture = Some(s(section, "activityImage")).filter(|u| is_web(u)).map(|url| Image {
            url: url.to_string(),
            size: ImageSize::Small,
            person: true,
            ..Default::default()
        });
        match picture {
            Some(picture) if !activity.is_empty() => items.push(plain(Element::Columns(vec![
                Column { width: Width::Auto, items: vec![plain(Element::Image(picture))], center: false, bottom: false, spacing: Spacing::None, separator: false, url: None },
                Column { width: Width::Stretch, items: activity, center: true, bottom: false, spacing: Spacing::Default, separator: false, url: None },
            ]))),
            _ => items.extend(activity),
        }
        let facts: Vec<(String, String)> = list(&section["facts"]).iter().map(|f| (s(f, "name").to_string(), s(f, "value").to_string())).collect();
        if !facts.is_empty() {
            items.push(plain(Element::Facts(facts)));
        }
        items.extend(text_item(s(section, "text"), Size::Default, false, false, Spacing::Default));
        let images: Vec<Image> = list(&section["images"])
            .iter()
            .filter(|i| is_web(s(i, "image")))
            .map(|i| Image { url: s(i, "image").to_string(), size: ImageSize::Medium, alt: s(i, "title").to_string(), ..Default::default() })
            .collect();
        if !images.is_empty() {
            items.push(plain(Element::ImageSet { images, size: ImageSize::Medium }));
        }
        let actions = connector_actions(&section["potentialAction"]);
        if !actions.is_empty() {
            items.push(plain(Element::Actions(actions)));
        }
        if !items.is_empty() {
            body.push(Item { element: Element::Container { items, style: Style::Default, url: None }, spacing: Spacing::Medium, separator: v["sections"].as_array().is_some_and(|s| s.len() > 1) });
        }
    }
    Card { body, actions: connector_actions(&v["potentialAction"]) }
}

fn connector_actions(v: &Value) -> Vec<Action> {
    list(v)
        .iter()
        .filter_map(|a| {
            let title = s(a, "name").to_string();
            let url = (s(a, "@type") == "OpenUri")
                .then(|| {
                    let targets = list(&a["targets"]);
                    let default = targets.iter().find(|t| is(t, "os", "default")).or(targets.first());
                    default.map(|t| s(t, "uri").to_string())
                })
                .flatten()
                .filter(|u| is_web(u));
            (!title.is_empty()).then_some(Action { title, url, primary: false })
        })
        .collect()
}

/// Adaptive Cards markdown → CommonMark for the text view. Cards treat a single line break
/// as a new line (CommonMark joins the lines), so those become hard breaks. List lines and
/// blank lines are left as they are.
pub fn markdown(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len() + 16);
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line.trim_end());
        let Some(next) = lines.get(i + 1) else { break };
        let hard = !line.trim().is_empty() && !next.trim().is_empty() && !is_list_line(next);
        out.push_str(if hard { "\\\n" } else { "\n" });
    }
    out.trim().to_string()
}

fn is_list_line(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("- ") || line.starts_with("* ") || line.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// RichTextBlock runs → one markdown paragraph (bold, italic, strikethrough, links).
/// Per-run colours and sizes are not kept; the view uses the first run's.
pub fn runs_markdown(runs: &[Run]) -> String {
    runs.iter()
        .map(|r| {
            // Markers hug the text: `* x*` is not emphasis in CommonMark.
            let core = r.text.trim();
            if core.is_empty() {
                return r.text.clone();
            }
            let (lead, trail) = (&r.text[..r.text.find(core).unwrap_or(0)], &r.text[r.text.trim_end().len()..]);
            let mut t = escape_markdown(core);
            if r.bold {
                t = format!("**{t}**");
            }
            if r.italic {
                t = format!("*{t}*");
            }
            if r.strike {
                t = format!("~~{t}~~");
            }
            match &r.url {
                Some(url) => format!("{lead}[{t}]({url}){trail}"),
                None => format!("{lead}{t}{trail}"),
            }
        })
        .collect()
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '_' | '[' | ']' | '~' | '`' | '<' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A card's text, for previews and copying: its texts and facts, one per line.
pub fn plain_text(card: &Card) -> String {
    fn walk(items: &[Item], out: &mut Vec<String>) {
        for item in items {
            match &item.element {
                Element::Text(t) => out.push(t.text.clone()),
                Element::RichText { runs, .. } => out.push(runs.iter().map(|r| r.text.as_str()).collect()),
                Element::Container { items, .. } => walk(items, out),
                Element::Columns(columns) => columns.iter().for_each(|c| walk(&c.items, out)),
                Element::Facts(facts) => out.extend(facts.iter().map(|(t, v)| format!("{t}: {v}"))),
                Element::Image(_) | Element::ImageSet { .. } | Element::Actions(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&card.body, &mut out);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swift_message(activity: &str) -> Message {
        let b64 = base64::engine::general_purpose::STANDARD.encode(activity);
        Message {
            message_type: "RichText/Media_Card".into(),
            content: format!(
                r#"<URIObject type="SWIFT.1" url_thumbnail="https://example.com/card.png">Card - access it on <a href="https://go.skype.com/cards.unsupported">https://go.skype.com/cards.unsupported</a>. <Title>Card</Title><Swift b64="{b64}"></Swift></URIObject>"#
            ),
            ..Default::default()
        }
    }

    fn texts(items: &[Item]) -> Vec<&Text> {
        items.iter().filter_map(|i| if let Element::Text(t) = &i.element { Some(t) } else { None }).collect()
    }

    #[test]
    fn workflows_alert_from_swift() {
        let m = swift_message(include_str!("../testdata/cards/workflows_alert.json"));
        let cards = cards(&m);
        assert_eq!(cards.len(), 1);
        let body = &cards[0].body;
        let t = texts(body);
        assert_eq!(t[0].text, "[RESOLVED] LowMemory DB (infra qa db-1 critical)");
        assert_eq!((t[0].size, t[0].bold, t[0].color, t[0].wrap), (Size::Large, true, Color::Good, true));
        assert!(t[1].text.starts_with("**Resolved**"));
        let Element::Actions(actions) = &body[2].element else { panic!("{:?}", body[2]) };
        assert_eq!(actions, &[Action { title: "View URL".into(), url: Some("https://grafana.example.com/alerting/list".into()), primary: false }]);
        let Element::Container { items, .. } = &body[3].element else { panic!() };
        assert!(body[3].separator);
        assert_eq!(texts(items)[0].size, Size::Small);
    }

    #[test]
    fn opsgenie_alert_has_facts_and_disabled_actions() {
        let m = swift_message(include_str!("../testdata/cards/opsgenie_alert.json"));
        let card = &cards(&m)[0];
        let Element::Container { items, .. } = &card.body[0].element else { panic!() };
        let Element::Columns(cols) = &items[0].element else { panic!() };
        assert_eq!(cols.iter().map(|c| c.width).collect::<Vec<_>>(), [Width::Auto, Width::Stretch]);
        let Element::Image(icon) = &cols[0].items[0].element else { panic!() };
        assert_eq!((icon.size, icon.height, icon.alt.as_str()), (ImageSize::Small, None, "Alert"));
        assert!(icon.url.starts_with("https://de-prod.asyncgw.teams.microsoft.com/urlp/"));
        let Element::Facts(facts) = &card.body[2].element else { panic!() };
        assert_eq!(facts[0], ("❗ Priority".to_string(), "P3".to_string()));
        assert_eq!(facts.len(), 4);
        // Submit and ShowCard need the bot: no URL. ShowCard's inputs aren't body elements.
        let titles: Vec<_> = card.actions.iter().map(|a| (a.title.as_str(), a.url.is_some())).collect();
        assert_eq!(&titles[..4], [("Acknowledge", false), ("Close", false), ("Assign to me", false), ("Assign", false)]);
        let Element::Container { items, .. } = &card.body[3].element else { panic!() };
        assert_eq!(items[1].spacing, Spacing::None);
    }

    #[test]
    fn leapsome_open_url() {
        let card = &cards(&swift_message(include_str!("../testdata/cards/leapsome_birthday.json")))[0];
        assert_eq!(texts(&card.body)[0].size, Size::Medium);
        assert_eq!(card.actions[0].url.as_deref(), Some("https://www.leapsome.com/app/#/profile/000000000000000000000000"));
    }

    #[test]
    fn jira_link_preview_from_properties() {
        let m = Message {
            message_type: "RichText/Html".into(),
            content: "<p>Ticket</p>".into(),
            properties: serde_json::json!({"cards": include_str!("../testdata/cards/jira_preview.json")}),
            ..Default::default()
        };
        let cards = cards(&m);
        assert_eq!(cards.len(), 1);
        let Element::Columns(cols) = &cards[0].body[0].element else { panic!() };
        assert_eq!(cols[0].width, Width::Px(34.));
        assert!(cols[0].center);
        let Element::Image(icon) = &cols[0].items[0].element else { panic!() };
        assert_eq!((icon.width, icon.height), (Some(30.), Some(30.)));
        let t = texts(&cols[1].items);
        assert!(t[0].text.starts_with("[INFRA-1: Investigate"));
        assert_eq!((t[0].max_lines, t[1].subtle, t[1].size), (Some(2), true, Size::Small));
        // The refresh action (Action.Execute) is not a button.
        assert!(cards[0].actions.is_empty());
    }

    #[test]
    fn announcement_banner_and_broken_cards_are_skipped() {
        let banner = serde_json::json!([{"contentType": "application/vnd.microsoft.teams.messaging-announcementBanner", "content": {"imageData": {}}}]);
        let m = Message { properties: serde_json::json!({"cards": banner.to_string()}), ..Default::default() };
        assert!(cards(&m).is_empty());
        assert!(cards(&Message { properties: serde_json::json!({"cards": "[]"}), ..Default::default() }).is_empty());
        assert!(cards(&swift_message("not json")).is_empty());
        // Only unknown elements: nothing to show.
        assert!(cards(&swift_message(r#"{"attachments":[{"contentType":"application/vnd.microsoft.card.adaptive","content":{"type":"AdaptiveCard","body":[{"type":"Input.Text","id":"x"}]}}]}"#)).is_empty());
    }

    #[test]
    fn unknown_elements_and_hidden_ones_are_skipped() {
        let card = attachment(&serde_json::json!({"contentType": ADAPTIVE, "content": {"type": "AdaptiveCard", "body": [
            {"type": "Media", "sources": []},
            {"type": "TextBlock", "text": "hidden", "isVisible": false},
            {"type": "TextBlock", "text": "shown", "weight": "Bolder", "color": "Attention"},
            {"type": "RichTextBlock", "inlines": ["plain ", {"type": "TextRun", "text": "link", "italic": true, "selectAction": {"type": "Action.OpenUrl", "url": "https://example.com"}}]},
            {"type": "ImageSet", "imageSize": "small", "images": [{"type": "Image", "url": "https://example.com/a.png"}, {"type": "Image", "url": "data:image/png;base64,AAAA"}]},
            {"type": "ColumnSet", "columns": [{"type": "Column", "width": 2, "items": []}, {"type": "Column", "width": "1", "items": []}, {"type": "Column"}]}
        ], "actions": [
            {"type": "Action.OpenUrl", "title": "Open", "url": "javascript:alert(1)"},
            {"type": "Action.ToggleVisibility", "title": "More"},
            {"type": "Action.Execute", "title": "Approve", "style": "positive"}
        ]}})).unwrap();
        assert_eq!(card.body.len(), 4);
        let t = texts(&card.body);
        assert_eq!((t[0].text.as_str(), t[0].bold, t[0].color), ("shown", true, Color::Attention));
        let Element::RichText { runs, .. } = &card.body[1].element else { panic!() };
        assert_eq!((runs[0].text.as_str(), runs[1].italic, runs[1].url.as_deref()), ("plain ", true, Some("https://example.com")));
        let Element::ImageSet { images, size } = &card.body[2].element else { panic!() };
        assert_eq!((images.len(), *size), (1, ImageSize::Small));
        let Element::Columns(cols) = &card.body[3].element else { panic!() };
        assert_eq!(cols.iter().map(|c| c.width).collect::<Vec<_>>(), [Width::Weight(2.), Width::Weight(1.), Width::Stretch]);
        // Only http(s) URLs open; everything else is a disabled button.
        assert!(card.actions.iter().all(|a| a.url.is_none()));
        assert!(card.actions[2].primary);
    }

    #[test]
    fn hero_and_thumbnail_cards() {
        let content = serde_json::json!({
            "title": "Seattle Center Monorail", "subtitle": "Seattle Center Monorail", "text": "The Seattle Center Monorail is an elevated train line.",
            "images": [{"url": "https://example.com/monorail.jpg", "alt": "Monorail"}],
            "buttons": [{"type": "openUrl", "title": "Official website", "value": "https://www.seattlemonorail.com"}, {"type": "imBack", "title": "Say hi", "value": "hi"}]
        });
        let hero = attachment(&serde_json::json!({"contentType": HERO, "content": content})).unwrap();
        let Element::Image(image) = &hero.body[0].element else { panic!() };
        assert_eq!((image.size, image.alt.as_str()), (ImageSize::Stretch, "Monorail"));
        assert_eq!(texts(&hero.body).iter().map(|t| t.subtle).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(hero.actions[0].url.as_deref(), Some("https://www.seattlemonorail.com"));
        assert_eq!(hero.actions[1].url, None);

        let thumb = attachment(&serde_json::json!({"contentType": THUMBNAIL, "content": content})).unwrap();
        let Element::Columns(cols) = &thumb.body[0].element else { panic!() };
        assert!(matches!(&cols[0].items[0].element, Element::Image(i) if i.size == ImageSize::Medium));
        assert_eq!(texts(&cols[1].items)[0].text, "Seattle Center Monorail");
    }

    #[test]
    fn connector_message_card() {
        let content = serde_json::json!({
            "@type": "MessageCard", "@context": "http://schema.org/extensions", "themeColor": "0076D7", "summary": "Larry Bryant created a new task",
            "title": "New task", "sections": [{
                "activityTitle": "Larry Bryant created a new task", "activitySubtitle": "On Project Tango", "activityImage": "https://example.com/avatar.png",
                "facts": [{"name": "Assigned to", "value": "Unassigned"}, {"name": "Due date", "value": "Mon May 01 2017"}], "markdown": true
            }],
            "potentialAction": [
                {"@type": "ActionCard", "name": "Add a comment", "inputs": [{"@type": "TextInput", "id": "comment"}]},
                {"@type": "OpenUri", "name": "Learn More", "targets": [{"os": "iOS", "uri": "https://example.com/ios"}, {"os": "default", "uri": "https://example.com/task"}]}
            ]
        });
        let card = attachment(&serde_json::json!({"contentType": O365, "content": content})).unwrap();
        assert_eq!(texts(&card.body)[0].text, "New task");
        let Element::Container { items, .. } = &card.body[1].element else { panic!() };
        let Element::Columns(cols) = &items[0].element else { panic!() };
        assert!(matches!(&cols[0].items[0].element, Element::Image(i) if i.person));
        assert_eq!(texts(&cols[1].items)[1].text, "On Project Tango");
        assert_eq!(items[1].element, Element::Facts(vec![("Assigned to".into(), "Unassigned".into()), ("Due date".into(), "Mon May 01 2017".into())]));
        assert_eq!(card.actions.iter().map(|a| (a.title.as_str(), a.url.as_deref())).collect::<Vec<_>>(), [("Add a comment", None), ("Learn More", Some("https://example.com/task"))]);
    }

    #[test]
    fn markdown_keeps_line_breaks() {
        assert_eq!(markdown("**Resolved**\n\nValue: A=0\nLabels:\n - a = 1\n - b = 2\r\n"), "**Resolved**\n\nValue: A=0\\\nLabels:\n - a = 1\n - b = 2");
        assert_eq!(markdown("1. one\n2. two"), "1. one\n2. two");
        assert_eq!(markdown("Hooray!\r"), "Hooray!");
    }

    #[test]
    fn rich_text_runs_to_markdown() {
        let runs = [
            Run { text: "Build ".into(), ..Default::default() },
            Run { text: "#42".into(), bold: true, url: Some("https://example.com/b/42".into()), ..Default::default() },
            Run { text: " failed_twice".into(), italic: true, strike: true, ..Default::default() },
        ];
        assert_eq!(runs_markdown(&runs), "Build [**\\#42**](https://example.com/b/42) ~~*failed\\_twice*~~");
    }

    #[test]
    fn plain_text_of_a_card() {
        let card = &cards(&swift_message(include_str!("../testdata/cards/opsgenie_alert.json")))[0];
        let text = plain_text(card);
        assert!(text.starts_with("Created in **example.atlassian.net**"));
        assert!(text.contains("✅ Status: Open"));
    }
}
