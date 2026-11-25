//! chatsvc: message history, sending and message actions.

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session, richtext};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Message {
    /// Server arrival time in ms; also the message id.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    #[serde(rename = "conversationid")]
    #[serde(deserialize_with = "crate::de::null_default")]
    pub conversation_id: String,
    #[serde(rename = "messagetype")]
    #[serde(deserialize_with = "crate::de::null_default")]
    pub message_type: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub content: String,
    /// Contact URL ending in the sender MRI; use [`Message::sender_mri`].
    #[serde(deserialize_with = "crate::de::null_default")]
    pub from: String,
    #[serde(rename = "imdisplayname")]
    pub display_name: Option<String>,
    #[serde(rename = "composetime")]
    pub compose_time: Option<String>,
    #[serde(rename = "originalarrivaltime")]
    pub arrival_time: Option<String>,
    #[serde(rename = "clientmessageid")]
    pub client_message_id: Option<String>,
    pub version: Option<String>,
    /// Channel threads: id of the post this message belongs to (equals `id` for the post itself).
    #[serde(rename = "rootMessageId")]
    pub root_message_id: Option<String>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub properties: serde_json::Value,
    /// Every other field, kept so the cache round-trips the server JSON unchanged.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// One reaction kind on a message, e.g. `like` × 3.
#[derive(Debug, Clone, PartialEq)]
pub struct Reaction {
    pub key: String,
    pub count: usize,
    pub mine: bool,
}

/// Reaction keys offered in the message hover bar, in Teams' order.
pub const QUICK_REACTIONS: [(&str, &str); 5] =
    [("like", "👍"), ("heart", "❤️"), ("laugh", "😆"), ("think", "🤔"), ("1f440_eyes", "👀")];

/// Teams' named emoji keys (reactions and inline `itemid`s) without a code-point prefix.
/// Taken from inline emoji `alt` texts and reaction keys seen in captures and live chats;
/// Teams' picker catalog (`emoji::by_key`) is checked first.
const NAMED_EMOJI: &[(&str, &str)] = &[
    ("bee", "🐝"), ("beer", "🍺"), ("blankface", "😶"), ("bomb", "💣"),
    ("cake", "🎂"), ("chai", "🍵"), ("cheers", "🥂"), ("cheese", "🧀"),
    ("clappinghands", "👏"), ("confused", "😕"), ("cool", "😎"), ("crossedfingers", "🤞"), ("cry", "😢"),
    ("cwl", "😂"), ("doh", "😫"), ("dropthemic", "🎤"), ("dull", "🙄"), ("emo", "😑"), ("expressionless", "😑"),
    ("facepalm", "🤦"), ("faceholdingbacktears", "🥹"), ("facewithspiraleyes", "😵‍💫"), ("fearful", "😨"),
    ("fire", "🔥"), ("fistbump", "👊"), ("follow", "👉"), ("games", "🎮"), ("gift", "🎁"), ("giggle", "🤭"),
    ("grinningfacewithsmilingeyes", "😄"), ("handsinair", "🙌"), ("heart", "❤️"), ("hi", "👋"), ("highfive", "✋"),
    ("holdon", "⌛"), ("hut", "🛖"), ("idea", "💡"), ("inlove", "🥰"), ("laugh", "😆"),
    ("launch", "🚀"), ("lemon", "🍋"), ("like", "👍"), ("loudlycrying", "😭"),
    ("magicwand", "🪄"), ("manshrug", "🤷‍♂️"), ("meltingface", "🫠"), ("mmm", "☺️"), ("muscle", "💪"),
    ("nerdy", "🤓"), ("ok", "👌"), ("party", "🥳"), ("peekingeye", "🫣"), ("penguin", "🐧"), ("pensive", "😔"),
    ("person_in_bed", "🛌"), ("pointupindex", "☝️"), ("praying", "🙏"), ("puke", "🤮"),
    ("relieved", "😌"), ("rock", "🤘"), ("rofl", "🤣"), ("sad", "🙁"), ("screamingfear", "😱"),
    ("seenoevil", "🙈"), ("shrug", "🤷"), ("smile", "🙂"), ("smilebaby", "👶"), ("smileeyes", "😊"),
    ("smilerobot", "🤖"), ("smilingfacewithtear", "🥲"), ("smirk", "😏"), ("soccerball", "⚽"), ("stareyes", "🤩"),
    ("sun", "🌞"), ("surprised", "😮"), ("swear", "🤬"), ("sweatgrinning", "😅"), ("teapot", "🫖"),
    ("think", "🤔"), ("tmi", "🤫"), ("tongueout", "😋"), ("upsidedownface", "🙃"), ("wink", "😉"),
    ("woman_climbing", "🧗‍♀️"), ("yes", "👍"),
];

/// Emoji for a reaction key (also an inline emoji's `itemid`). Teams uses classic names
/// (`like`, `launch`…), code points in hex followed by a name (`2795_heavyplussign`,
/// `1f469_200d_1f4bb_womantechnologist`), a `-toneN` skin-tone suffix on either, and
/// `name;{ams id}` for the organisation's custom emoji. Unknown keys become `:name:`.
pub fn reaction_emoji(key: &str) -> String {
    // Custom emoji are images on AMS; their name is the best text we have.
    if let Some((name, _)) = key.split_once(';') {
        return format!(":{name}:");
    }
    let name = key;
    let (base, tone) = match name.rsplit_once("-tone") {
        Some((base, n)) => (base, n.parse::<u32>().ok().filter(|n| (1..=5).contains(n))),
        None => (name, None),
    };
    let tone = tone.and_then(|n| char::from_u32(0x1f3fa + n)).map(String::from).unwrap_or_default();
    if let Some(e) = crate::emoji::by_key(base) {
        return format!("{}{tone}", e.emoji);
    }
    if let Some((_, e)) = NAMED_EMOJI.iter().find(|(k, _)| *k == base) {
        return format!("{e}{tone}");
    }
    let emoji: String = base
        .split('_')
        .map_while(|part| u32::from_str_radix(part, 16).ok().filter(|_| part.len() >= 2).and_then(char::from_u32))
        .collect();
    if emoji.is_empty() { format!(":{name}:") } else { format!("{emoji}{tone}") }
}

impl Message {
    pub fn sender_mri(&self) -> &str {
        self.from.rsplit('/').next().unwrap_or(&self.from)
    }

    pub fn arrival_ms(&self) -> i64 {
        self.id.parse().unwrap_or(0)
    }

    /// Channel threads: the post this message belongs to. Trouter pushes have no
    /// `rootMessageId`, only `conversationLink` ending in `;messageid={root}`.
    pub fn thread_root(&self) -> Option<&str> {
        self.root_message_id.as_deref().or_else(|| {
            let link = self.extra.get("conversationLink")?.as_str()?;
            link.rsplit_once(";messageid=").map(|(_, root)| root)
        })
    }

    pub fn is_deleted(&self) -> bool {
        self.properties.get("deletetime").is_some()
    }

    pub fn is_edited(&self) -> bool {
        self.properties.get("edittime").is_some()
    }

    /// Signals that aren't chat history: typing, and read-horizon pushes (no id, so no time).
    pub fn is_control(&self) -> bool {
        self.message_type.starts_with("Control/") || self.message_type == "ThreadActivity/MemberConsumptionHorizonUpdate"
    }

    /// Reactions grouped by key. `properties.emotions` is an array, or a JSON string of one.
    /// Reactions to show: without our hidden "saved" [`STAR`].
    pub fn reactions(&self, my_mri: &str) -> Vec<Reaction> {
        self.all_reactions(my_mri).into_iter().filter(|r| r.key != STAR).collect()
    }

    /// We saved this message (our [`STAR`] reaction on it).
    pub fn is_saved(&self, my_mri: &str) -> bool {
        self.all_reactions(my_mri).iter().any(|r| r.key == STAR && r.mine)
    }

    fn all_reactions(&self, my_mri: &str) -> Vec<Reaction> {
        let parsed;
        let list = match self.properties.get("emotions") {
            Some(serde_json::Value::Array(a)) => a,
            Some(serde_json::Value::String(s)) => match serde_json::from_str::<serde_json::Value>(s) {
                Ok(serde_json::Value::Array(a)) => {
                    parsed = a;
                    &parsed
                }
                _ => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        list.iter()
            .filter_map(|e| {
                let key = e.get("key")?.as_str()?.to_string();
                let users = e.get("users")?.as_array()?;
                let mine = users.iter().any(|u| u.get("mri").and_then(|m| m.as_str()).is_some_and(|m| m.ends_with(my_mri)));
                (!users.is_empty()).then_some(Reaction { key, count: users.len(), mine })
            })
            .collect()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MessagePage {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub messages: Vec<Message>,
    #[serde(rename = "_metadata")]
    #[serde(deserialize_with = "crate::de::null_default")]
    pub metadata: PageMetadata,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PageMetadata {
    /// Older messages (absent on the last page).
    pub backward_link: Option<String>,
}

fn encode(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

/// Newest messages first, limited to those that arrived at or after `start_time_ms`
/// (`1` = whole history). Older ones are reached through `backward_link`.
pub async fn latest(session: &Session, conversation_id: &str, page_size: u32, start_time_ms: i64) -> Result<MessagePage> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatService").ok_or(Error::Other("no chatService in regionGtms".into()))?;
    let url = format!(
        "{base}/v1/users/ME/conversations/{}/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize={page_size}&startTime={start_time_ms}",
        encode(conversation_id)
    );
    page(session, &url).await
}

/// One message, as currently stored on the server (after edits/reactions).
pub async fn get_message(session: &Session, conversation_id: &str, message_id: &str) -> Result<Message> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .get(format!(
            "{base}/v1/users/ME/conversations/{}/messages/{message_id}?view=msnp24Equivalent|supportsMessageProperties",
            encode(conversation_id)
        ))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc get message", status.as_u16(), resp.text().await?));
    }
    let mut message: Message = resp.json().await?;
    if message.conversation_id.is_empty() {
        message.conversation_id = conversation_id.to_string();
    }
    Ok(message)
}

/// Follows a `backwardLink` URL returned by the server.
pub async fn page(session: &Session, url: &str) -> Result<MessagePage> {
    let skype = session.skype_token().await?;
    let resp = session
        .http()
        .get(url)
        .header("Authentication", format!("skypetoken={}", skype.token))
        .header("behavioroverride", "redirectAs404")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc messages", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// A message to send.
#[derive(Debug, Default, Clone)]
pub struct Outgoing {
    /// Message HTML; mentions are `<span itemtype="http://schema.skype.com/Mention" itemscope itemid="{i}">Name</span>`
    /// where `i` is the index into `mentions` (see [`mention_html`]).
    pub html: String,
    pub mentions: Vec<Mention>,
    /// AMS object ids of inline images (see `ams::upload_image`).
    pub ams_refs: Vec<String>,
    /// Channel thread to reply into (the post's id).
    pub reply_to: Option<String>,
    /// Message being quoted ("Reply" in chats): shown above the text, like Teams.
    pub quote: Option<Quote>,
    /// Attached files, `properties.files` entries (`teams::file_entry`).
    pub files: Vec<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct Quote {
    pub message_id: String,
    pub sender_mri: String,
    pub sender_name: String,
    /// Plain text of the quoted message (shortened for the preview).
    pub text: String,
}

/// Teams' quote preview length.
const QUOTE_PREVIEW_CHARS: usize = 200;

fn quote_html(q: &Quote) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut preview: String = q.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if preview.chars().count() > QUOTE_PREVIEW_CHARS {
        preview = preview.chars().take(QUOTE_PREVIEW_CHARS).collect::<String>() + "…";
    }
    format!(
        r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="{id}"><strong itemprop="mri" itemid="{mri}">{name}</strong><span itemprop="time" itemid="{id}"></span><p itemprop="preview">{preview}</p></blockquote>"#,
        id = q.message_id,
        mri = q.sender_mri,
        name = esc(&q.sender_name),
        preview = esc(&preview),
    )
}

#[derive(Debug, Clone)]
pub struct Mention {
    pub mri: String,
    pub display_name: String,
    /// `person`, or `channel` / `team` for @channel and @team mentions.
    pub mention_type: String,
}

pub fn mention_html(index: usize, display_name: &str) -> String {
    format!(
        r#"<span itemtype="http://schema.skype.com/Mention" itemscope itemid="{index}">{}</span>"#,
        display_name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    )
}

/// `{conv}` or, for a channel reply, `{conv};messageid={root}`, URL-encoded.
fn target(conversation_id: &str, reply_to: Option<&str>) -> String {
    match reply_to {
        Some(root) => encode(&format!("{conversation_id};messageid={root}")),
        None => encode(conversation_id),
    }
}

async fn chat_base(session: &Session) -> Result<(String, String)> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatService").ok_or(Error::Other("no chatService in regionGtms".into()))?.to_string();
    Ok((base, skype.token))
}

fn message_body(conversation_id: &str, out: &Outgoing, me: &str, name: &str, client_message_id: &str) -> serde_json::Value {
    let now = chrono_like_now();
    let mentions: Vec<_> = out
        .mentions
        .iter()
        .enumerate()
        .map(|(i, m)| serde_json::json!({"@type": "http://schema.skype.com/Mention", "itemid": i,
            "mri": m.mri, "mentionType": m.mention_type, "displayName": m.display_name}))
        .collect();
    let (content, quoted) = match &out.quote {
        Some(q) => {
            let id: i64 = q.message_id.parse().unwrap_or(0);
            let refs = serde_json::json!([{"messageId": id, "sender": q.sender_mri, "time": id, "message": null,
                "validationResult": "Valid", "sharedRefId": null, "replyChainId": null}]);
            (format!("{}{}", quote_html(q), out.html), Some(refs.to_string()))
        }
        None => (out.html.clone(), None),
    };
    let mut body = serde_json::json!({
        "id": "-1",
        "type": "Message",
        "conversationid": conversation_id,
        "conversationLink": format!("blah/{conversation_id}"),
        "from": me,
        "fromUserId": me,
        "composetime": now,
        "originalarrivaltime": now,
        "content": content,
        "messagetype": "RichText/Html",
        "contenttype": "Text",
        "imdisplayname": name,
        "clientmessageid": client_message_id,
        "callId": "",
        "state": 0,
        "version": "0",
        "amsreferences": out.ams_refs,
        "properties": {"importance": "", "subject": "", "title": "", "cards": "[]", "links": "[]",
                       "mentions": serde_json::to_string(&mentions).unwrap(), "onbehalfof": null, "files": serde_json::to_string(&out.files).unwrap(),
                       "policyViolation": null, "formatVariant": "TEAMS"},
        "crossPostChannels": [],
    });
    if let Some(refs) = quoted {
        // The server validates these itself (it then sets `hasValidMsgReferences`).
        body["properties"]["qtdMsgs"] = refs.into();
    }
    body
}

/// Teams' "Forward" (web client's `postForwardMessage`): the server posts `original` into
/// `target` as a Forward card under our optional `note`. A plain send with
/// `originalMessageContext` is refused (400, "not allowed in send message request").
pub async fn forward(session: &Session, original: &Message, target: &str, note: &str) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let account = session.account().await;
    let me = format!("8:orgid:{}", account.oid);
    let html = if note.trim().is_empty() { String::new() } else { richtext::compose_html(note) };
    let out = Outgoing { html, ..Default::default() };
    let mut note = message_body(target, &out, &me, &account.name, &rand::random::<u64>().to_string());
    // 400 "Files property is not allowed in forward message addtional content."
    if let Some(p) = note["properties"].as_object_mut() {
        p.remove("files");
    }
    let body = serde_json::json!({
        "targetThreadIds": [target],
        "messageIds": [original.id],
        "additionalMessage": note,
        "templateId": "basic_forward_message_template",
    });
    let resp = session
        .http()
        .post(format!("{base}/v1/users/ME/conversations/{}/messages/forward", encode(&original.conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(Error::Status("chatsvc forward", status.as_u16(), text));
    }
    log::debug!("forward response: {text}");
    Ok(())
}

/// Sends a message and returns the server message id. Body mirrors the web client's.
pub async fn send(session: &Session, conversation_id: &str, out: &Outgoing) -> Result<String> {
    let (base, token) = chat_base(session).await?;
    let account = session.account().await;
    let me = format!("8:orgid:{}", account.oid);
    let body = message_body(conversation_id, out, &me, &account.name, &rand::random::<u64>().to_string());
    let resp = session
        .http()
        .post(format!("{base}/v1/users/ME/conversations/{}/messages", target(conversation_id, out.reply_to.as_deref())))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .header("x-ms-migration", "True")
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc send", status.as_u16(), resp.text().await?));
    }
    #[derive(Deserialize)]
    struct Sent {
        #[serde(rename = "OriginalArrivalTime")]
        arrival: i64,
    }
    Ok(resp.json::<Sent>().await?.arrival.to_string())
}

/// The edit of `original` whose composer text (from [`richtext::edit_parts`]) is now
/// `text`: mentions still written as `@Name`, inline images and the quote are kept.
pub fn edited(original: &Message, text: &str) -> Outgoing {
    let parts = richtext::edit_parts(&original.content);
    let known: Vec<serde_json::Value> = original
        .properties
        .get("mentions")
        .and_then(|m| m.as_str())
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or_default();
    let mut html = richtext::compose_html(text);
    // Message links keep the text they had ("Sender: preview...").
    html = richtext::pretty_message_links(&html, &|url| parts.links.iter().find(|(_, u)| u == url).map(|(l, _)| l.clone()));
    let mut mentions = Vec::new();
    for (itemid, name) in &parts.mentions {
        let Some(m) = known.iter().find(|m| m["itemid"].as_i64().map(|i| i.to_string()).as_deref().or(m["itemid"].as_str()) == Some(itemid)) else {
            continue;
        };
        let needle = format!("@{}", richtext::escape(name));
        if html.contains(&needle) {
            html = html.replacen(&needle, &mention_html(mentions.len(), name), 1);
            let field = |k: &str| m[k].as_str().unwrap_or_default().to_string();
            mentions.push(Mention { mri: field("mri"), display_name: name.clone(), mention_type: field("mentionType") });
        }
    }
    for img in &parts.images {
        html.push_str(&format!("<p>{img}</p>"));
    }
    if let Some(quote) = parts.quote {
        html.insert_str(0, &quote);
    }
    let ams_refs = original.extra.get("amsreferences").and_then(|r| serde_json::from_value(r.clone()).ok()).unwrap_or_default();
    // The edit replaces the whole message: keep its attached files.
    let files = original.properties.get("files").and_then(|f| f.as_str()).and_then(|f| serde_json::from_str(f).ok()).unwrap_or_default();
    Outgoing { html, mentions, ams_refs, files, ..Default::default() }
}

/// Replaces the content of one of our messages.
pub async fn edit(session: &Session, original: &Message, out: &Outgoing) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let account = session.account().await;
    let me = format!("8:orgid:{}", account.oid);
    let client_id = original.client_message_id.clone().unwrap_or_default();
    let mut body = message_body(&original.conversation_id, out, &me, &account.name, &client_id);
    body["id"] = original.id.clone().into();
    body["version"] = chrono_like_now().into();
    body["properties"]["edittime"] = now_ms().into();
    if let Some(refs) = original.properties.get("qtdMsgs") {
        body["properties"]["qtdMsgs"] = refs.clone(); // the quote block is kept by `edited`
    }
    let resp = session
        .http()
        .put(format!("{base}/v1/users/ME/conversations/{}/messages/{}", encode(&original.conversation_id), original.id))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&body)
        .send()
        .await?;
    check(resp, "chatsvc edit").await
}

/// Soft-deletes one of our messages (Teams shows "This message has been deleted").
pub async fn delete(session: &Session, conversation_id: &str, message_id: &str) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .delete(format!("{base}/v1/users/ME/conversations/{}/messages/{message_id}?behavior=softDelete", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .send()
        .await?;
    check(resp, "chatsvc delete").await
}

/// "…is typing" notification; Teams re-sends it every few seconds while typing.
pub async fn send_typing(session: &Session, conversation_id: &str) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .post(format!("{base}/v1/users/ME/conversations/{}/messages", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("x-ms-request-priority", "10")
        .json(&serde_json::json!({"content": "", "contenttype": "Application/Message", "messagetype": "Control/Typing"}))
        .send()
        .await?;
    check(resp, "chatsvc typing").await
}

/// Adds (`add = true`) or removes our reaction `key` (e.g. `like`) on a message.
pub async fn set_reaction(session: &Session, conversation_id: &str, message_id: &str, key: &str, add: bool) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let url = format!(
        "{base}/v1/users/ME/conversations/{}/messages/{message_id}/properties?name=emotions",
        encode(conversation_id)
    );
    let req = if add {
        session.http().put(url).json(&serde_json::json!({"emotions": {"key": key, "value": now_ms()}}))
    } else {
        session.http().delete(url).json(&serde_json::json!({"emotions": {"key": key}}))
    };
    let resp = req
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .send()
        .await?;
    check(resp, "chatsvc reaction").await
}

/// Marks the conversation read up to `message` (read receipts / unread state).
pub async fn mark_read(session: &Session, conversation_id: &str, message: &Message) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let client_id = message.client_message_id.clone().unwrap_or_else(|| message.id.clone());
    let horizon = format!("{};{};{client_id}", message.id, now_ms());
    let resp = session
        .http()
        .put(format!("{base}/v1/users/ME/conversations/{}/properties?name=consumptionhorizon", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&serde_json::json!({"consumptionhorizon": horizon}))
        .send()
        .await?;
    check(resp, "chatsvc mark read").await
}

async fn put_property(session: &Session, conversation_id: &str, name: &str, value: serde_json::Value) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .put(format!("{base}/v1/users/ME/conversations/{}/properties?name={name}", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&serde_json::json!({ name: value }))
        .send()
        .await?;
    check(resp, "chatsvc property").await
}

/// Mutes (no notifications) or unmutes a chat (`alerts` property, as strings).
pub async fn set_muted(session: &Session, conversation_id: &str, muted: bool) -> Result<()> {
    put_property(session, conversation_id, "alerts", (if muted { "false" } else { "true" }).into()).await
}

/// Hides a chat from the list until its next message (`unpinnedTime` = now), or shows it again
/// (the property removed). CSA reports it back as `unpinnedTime` / `hiddenTime`.
pub async fn set_hidden(session: &Session, conversation_id: &str, hidden: bool) -> Result<()> {
    if hidden {
        return put_property(session, conversation_id, "unpinnedTime", now_ms().into()).await;
    }
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .delete(format!("{base}/v1/users/ME/conversations/{}/properties?name=unpinnedTime", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&serde_json::json!({"unpinnedTime": ""}))
        .send()
        .await?;
    check(resp, "chatsvc property").await
}

/// Renames a group chat (thread `topic`; everyone sees it). Not verified live.
pub async fn set_topic(session: &Session, thread_id: &str, topic: &str) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .put(format!("{base}/v1/threads/{}/properties?name=topic", encode(thread_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .json(&serde_json::json!({ "topic": topic }))
        .send()
        .await?;
    check(resp, "chatsvc set topic").await
}

/// Adds (`add`) or removes a member of a group chat; removing ourselves leaves the chat.
/// Everyone sees it. Not verified live.
pub async fn set_member(session: &Session, thread_id: &str, mri: &str, add: bool) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let url = format!("{base}/v1/threads/{}/members/{}", encode(thread_id), encode(mri));
    let req = if add { session.http().put(url).json(&serde_json::json!({"role": "User"})) } else { session.http().delete(url) };
    let resp = req.header("Authentication", format!("skypetoken={token}")).send().await?;
    check(resp, "chatsvc thread member").await
}

/// Marks a chat unread from `message` on (Teams' "Mark as unread").
pub async fn mark_unread(session: &Session, conversation_id: &str, message: &Message) -> Result<()> {
    let client_id = message.client_message_id.clone().unwrap_or_else(|| message.id.clone());
    put_property(session, conversation_id, "consumptionHorizonBookmark", format!("{};{};{client_id}", message.id, now_ms()).into()).await
}

/// Clears an unread bookmark (after "Mark as unread", reading it again).
pub async fn clear_unread_bookmark(session: &Session, conversation_id: &str) -> Result<()> {
    put_property(session, conversation_id, "consumptionHorizonBookmark", format!("0;{};0", now_ms()).into()).await
}

/// Saved messages ("Save this message"): copies of the saved messages, each with a
/// `starred` property pointing at the original (web client's `saveMessage`, 2026-11).
pub const STARRED: &str = "48:starred";
/// The reaction key Teams puts on a message we saved (hidden, like Teams).
pub const STAR: &str = "star";

/// A saved message's `starred` property: where the original is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Starred {
    #[serde(deserialize_with = "crate::de::number_or_string")]
    pub message_id: String,
    #[serde(deserialize_with = "crate::de::number_or_string")]
    pub parent_message_id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub thread_id: String,
    /// The original's sender.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub mri: String,
    pub original_compose_time: Option<String>,
}

impl Starred {
    /// From a [`STARRED`] message. Unsaved ones (old clients mark them `{"key":"isDeleted"}`,
    /// new ones delete them) give `None`.
    pub fn of(m: &Message) -> Option<Self> {
        if m.is_deleted() {
            return None;
        }
        let s: Self = serde_json::from_value(m.properties.get("starred")?.clone()).ok()?;
        (!s.message_id.is_empty() && !s.thread_id.is_empty()).then_some(s)
    }
}

fn starred_body(original: &Message) -> serde_json::Value {
    let id = &original.id;
    serde_json::json!({
        "type": "Message",
        "messagetype": original.message_type,
        "contenttype": "Text",
        "content": original.content,
        "imdisplayname": original.display_name,
        "clientmessageid": rand::random::<u64>().to_string(),
        "properties": {"starred": {
            "@type": "http://schema.skype.com/StarredMessage",
            "creatorType": "person",
            "messageId": id,
            "mri": original.sender_mri(),
            "originalComposeTime": original.compose_time.as_ref().or(original.arrival_time.as_ref()),
            "parentMessageId": original.thread_root().unwrap_or(id),
            "threadId": original.conversation_id,
        }},
    })
}

/// Saves a message like Teams: our `star` reaction on it, then a copy in [`STARRED`].
pub async fn save(session: &Session, original: &Message) -> Result<()> {
    set_reaction(session, &original.conversation_id, &original.id, STAR, true).await?;
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .post(format!("{base}/v1/users/ME/conversations/{}/messages", encode(STARRED)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&starred_body(original))
        .send()
        .await?;
    if let Err(e) = check(resp, "chatsvc save").await {
        // As the web client does: no half-saved message.
        let _ = set_reaction(session, &original.conversation_id, &original.id, STAR, false).await;
        return Err(e);
    }
    Ok(())
}

/// The saved messages ([`STARRED`] copies still saved), newest save first.
/// shortcut: the newest 200 only; page `backward_link` if someone saves more.
pub async fn saved(session: &Session) -> Result<Vec<Message>> {
    let page = latest(session, STARRED, 200, 1).await?;
    Ok(page.messages.into_iter().filter(|m| Starred::of(m).is_some()).collect())
}

/// Unsaves: removes the `star` reaction and deletes the copies in [`STARRED`].
pub async fn unsave(session: &Session, conversation_id: &str, message_id: &str) -> Result<()> {
    set_reaction(session, conversation_id, message_id, STAR, false).await?;
    let saved = saved(session).await?;
    let copies = saved.iter().filter(|m| Starred::of(m).is_some_and(|s| s.thread_id == conversation_id && s.message_id == message_id));
    for copy in copies {
        delete(session, STARRED, &copy.id).await?;
    }
    Ok(())
}

/// Marks one message read (`isread`, used by the activity feed).
pub async fn set_message_read(session: &Session, conversation_id: &str, message_id: &str) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .put(format!(
            "{base}/v1/users/ME/conversations/{}/messages/{message_id}/properties?name=isread",
            encode(conversation_id)
        ))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&serde_json::json!({"isread": "true"}))
        .send()
        .await?;
    check(resp, "chatsvc set isread").await
}

/// The user's own chat-service properties (`readReceiptsEnabled`, `locale`, …).
pub async fn user_properties(session: &Session) -> Result<serde_json::Value> {
    let (base, token) = chat_base(session).await?;
    let resp = session.http().get(format!("{base}/v1/users/ME/properties")).header("Authentication", format!("skypetoken={token}")).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc user properties", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// A conversation's own properties (horizon, bookmark, …).
pub async fn conversation_properties(session: &Session, conversation_id: &str) -> Result<serde_json::Value> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .get(format!("{base}/v1/users/ME/conversations/{}?view=msnp24Equivalent", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc conversation", status.as_u16(), resp.text().await?));
    }
    let mut conv: serde_json::Value = resp.json().await?;
    Ok(conv["properties"].take())
}

/// The most recent conversations (`{"conversations":[{id, threadProperties{topic, threadType, …}}]}`), newest first.
pub async fn recent_conversations(session: &Session, page_size: u32) -> Result<serde_json::Value> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .get(format!("{base}/v1/users/ME/conversations?view=msnp24Equivalent&pageSize={page_size}"))
        .header("Authentication", format!("skypetoken={token}"))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc conversations", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// A thread with its members and properties (`properties.meeting` for a meeting chat).
pub async fn thread(session: &Session, thread_id: &str) -> Result<serde_json::Value> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .get(format!("{base}/v1/threads/{}", encode(thread_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc thread", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// A member's read position in a chat: they have read up to message `read_up_to`.
#[derive(Debug, Clone, PartialEq)]
pub struct Horizon {
    pub mri: String,
    pub read_up_to: i64,
}

/// Every member's consumption horizon (read receipts), as the web client fetches them.
pub async fn consumption_horizons(session: &Session, conversation_id: &str) -> Result<Vec<Horizon>> {
    let (base, token) = chat_base(session).await?;
    let resp = session
        .http()
        .get(format!("{base}/v1/threads/{}/consumptionhorizons", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("chatsvc consumption horizons", status.as_u16(), resp.text().await?));
    }
    Ok(parse_horizons(&resp.json().await?))
}

/// `{"consumptionhorizons":[{"id": mri, "consumptionhorizon": "{msgId};{readAtMs};{clientMsgId}"}]}`.
pub fn parse_horizons(body: &serde_json::Value) -> Vec<Horizon> {
    let Some(list) = body["consumptionhorizons"].as_array() else { return Vec::new() };
    list.iter()
        .filter_map(|h| {
            let mri = h["id"].as_str()?.to_string();
            let read_up_to = h["consumptionhorizon"].as_str()?.split(';').next()?.parse().ok()?;
            Some(Horizon { mri, read_up_to })
        })
        .collect()
}

/// Members other than `me` who have read message `message_id`.
pub fn seen_by<'a>(horizons: &'a [Horizon], message_id: &str, me: &str) -> Vec<&'a str> {
    let Ok(id) = message_id.parse::<i64>() else { return Vec::new() };
    horizons.iter().filter(|h| !h.mri.ends_with(me) && h.read_up_to >= id).map(|h| h.mri.as_str()).collect()
}

/// "Mark all as read": one consumption horizon per (conversation, newest message).
pub async fn mark_all_read(session: &Session, newest: &[(String, Message)]) -> Result<()> {
    let (base, token) = chat_base(session).await?;
    let now = now_ms();
    let conversations: Vec<_> = newest
        .iter()
        .map(|(conv, m)| {
            let client_id = m.client_message_id.clone().unwrap_or_else(|| m.id.clone());
            serde_json::json!({"id": conv, "properties": {"consumptionhorizon": format!("{};{now};{client_id}", m.id)}})
        })
        .collect();
    let resp = session
        .http()
        .patch(format!("{base}/v1/users/ME/conversations"))
        .header("Authentication", format!("skypetoken={token}"))
        .header("behavioroverride", "redirectAs404")
        .json(&serde_json::json!({ "conversations": conversations }))
        .send()
        .await?;
    check(resp, "chatsvc mark all read").await
}

async fn check(resp: reqwest::Response, what: &'static str) -> Result<()> {
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status(what, status.as_u16(), resp.text().await?));
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// ISO-8601 UTC timestamp with milliseconds, e.g. `2026-10-30T13:56:00.393Z`.
fn chrono_like_now() -> String {
    let ms = now_ms();
    let (secs, millis) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reactions_grouped_and_mine() {
        let m = Message {
            properties: serde_json::json!({"emotions": [
                {"key": "like", "users": [{"mri": "8:orgid:me", "time": 1}, {"mri": "8:orgid:x", "time": 2}]},
                {"key": "heart", "users": []}]}),
            ..Default::default()
        };
        assert_eq!(m.reactions("me"), vec![Reaction { key: "like".into(), count: 2, mine: true }]);
        let s = Message { properties: serde_json::json!({"emotions": r#"[{"key":"laugh","users":[{"mri":"8:orgid:y"}]}]"#}), ..Default::default() };
        assert_eq!(s.reactions("me"), vec![Reaction { key: "laugh".into(), count: 1, mine: false }]);
    }

    #[test]
    fn reaction_keys_to_emoji() {
        assert_eq!(reaction_emoji("like"), "👍");
        assert_eq!(reaction_emoji("2795_heavyplussign"), "➕");
        assert_eq!(reaction_emoji("1f469_200d_1f4bb_womantechnologist"), "👩‍💻");
        assert_eq!(reaction_emoji("smilebaby"), "👶");
        assert_eq!(reaction_emoji("launch"), "🚀");
        assert_eq!(reaction_emoji("cwl"), "😂");
        assert_eq!(reaction_emoji("yes-tone2"), "👍🏼");
        assert_eq!(reaction_emoji("1f932_palmsuptogether-tone2"), "🤲🏼");
        assert_eq!(reaction_emoji("korial;0-nde-d4-1914b1a854236026812bf529b27fcc62"), ":korial:");
        assert_eq!(reaction_emoji("yes;0-nde-d1-d4fc5c794857f2db91c25ef1a2f9bb15"), ":yes:");
        assert_eq!(reaction_emoji("brandnewkey"), ":brandnewkey:");
        // Every named key maps to an emoji, never back to text.
        assert!(NAMED_EMOJI.iter().all(|(k, e)| !e.is_empty() && !e.is_ascii() && reaction_emoji(k) == *e));
    }

    #[test]
    fn control_messages() {
        let m = |t: &str| Message { message_type: t.into(), ..Default::default() };
        assert!(m("Control/Typing").is_control());
        assert!(m("ThreadActivity/MemberConsumptionHorizonUpdate").is_control());
        assert!(!m("ThreadActivity/AddMember").is_control());
        assert!(!m("RichText/Html").is_control());
    }

    #[test]
    fn unknown_fields_round_trip() {
        let json = r#"{"id":"1","messagetype":"Text","content":"a","from":"x","rootMessageId":"1","annotationsSummary":{"a":1}}"#;
        let m: Message = serde_json::from_str(json).unwrap();
        assert_eq!(m.root_message_id.as_deref(), Some("1"));
        let back = serde_json::to_value(&m).unwrap();
        assert_eq!(back["annotationsSummary"]["a"], 1);
    }

    /// Live shapes (2026-11-19, a channel reply from GET vs the same reply as cached from a Trouter push), anonymised.
    #[test]
    fn thread_root_falls_back_to_the_conversation_link() {
        let link = "https://notifications.skype.net/v1/users/ME/conversations/19:abc@thread.tacv2;messageid=100";
        let get = format!(r#"{{"id":"200","from":"x","rootMessageId":"100","conversationLink":"{link}"}}"#);
        let push = format!(r#"{{"id":"200","from":"x","rootMessageId":null,"conversationLink":"{link}"}}"#);
        let chat = r#"{"id":"300","from":"x","conversationLink":"https://notifications.skype.net/v1/users/ME/conversations/19:abc@thread.v2"}"#;
        for json in [get.as_str(), push.as_str()] {
            assert_eq!(serde_json::from_str::<Message>(json).unwrap().thread_root(), Some("100"));
        }
        assert_eq!(serde_json::from_str::<Message>(chat).unwrap().thread_root(), None);
    }

    #[test]
    fn reply_target_and_mentions() {
        assert_eq!(target("19:c@thread.tacv2", Some("17")), "19%3Ac%40thread.tacv2%3Bmessageid%3D17");
        let out = Outgoing {
            html: format!("<p>hi {}</p>", mention_html(0, "Jane <J>")),
            mentions: vec![Mention { mri: "8:orgid:j".into(), display_name: "Jane <J>".into(), mention_type: "person".into() }],
            ..Default::default()
        };
        let body = message_body("19:x", &out, "8:orgid:me", "Me", "42");
        assert!(body["content"].as_str().unwrap().contains(r#"itemid="0">Jane &lt;J&gt;</span>"#));
        let mentions: serde_json::Value = serde_json::from_str(body["properties"]["mentions"].as_str().unwrap()).unwrap();
        assert_eq!(mentions[0]["mri"], "8:orgid:j");
        assert_eq!(mentions[0]["itemid"], 0);
    }

    #[test]
    fn edit_keeps_mentions_images_and_quote() {
        let original = Message {
            content: concat!(
                r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="17"><strong itemprop="mri" itemid="8:orgid:b">Bob</strong><p itemprop="preview">q</p></blockquote>"#,
                r#"<p>Hi <span itemtype="http://schema.skype.com/Mention" itemscope itemid="0">Jane</span> and "#,
                r#"<span itemscope itemid="1" itemtype="http://schema.skype.com/Mention">General</span></p>"#,
                r#"<p><img src="https://eu-api.asm.skype.com/v1/objects/0-x/views/imgo" itemtype="http://schema.skype.com/AMSImage" id="0-x"></p>"#,
            )
            .into(),
            properties: serde_json::json!({
                "mentions": r#"[{"itemid":0,"mri":"8:orgid:j","mentionType":"person","displayName":"Jane"},{"itemid":"1","mri":"19:g@thread.tacv2","mentionType":"channel","displayName":"General"}]"#,
                "files": r#"[{"fileName":"a.pdf"}]"#,
            }),
            extra: serde_json::from_str(r#"{"amsreferences":["0-x"]}"#).unwrap(),
            ..Default::default()
        };
        let text = richtext::edit_parts(&original.content).text;
        assert_eq!(text, "Hi @Jane and @General");
        let out = edited(&original, "Hi @Jane and @General, fixed typo");
        assert!(out.html.starts_with("<blockquote"), "{}", out.html);
        assert!(out.html.contains(&format!("Hi {} and {}, fixed typo", mention_html(0, "Jane"), mention_html(1, "General"))), "{}", out.html);
        assert!(out.html.contains("AMSImage"));
        assert_eq!(out.ams_refs, vec!["0-x".to_string()]);
        assert_eq!(out.files, vec![serde_json::json!({"fileName": "a.pdf"})], "attached files are kept");
        assert_eq!((out.mentions[0].mri.as_str(), out.mentions[1].mention_type.as_str()), ("8:orgid:j", "channel"));
        // A mention removed from the text is dropped.
        assert_eq!(edited(&original, "Hi all").mentions.len(), 0);
    }

    #[test]
    fn quoted_reply_body() {
        let out = Outgoing {
            html: "<p>yes</p>".into(),
            quote: Some(Quote {
                message_id: "1793037771848".into(),
                sender_mri: "8:orgid:x".into(),
                sender_name: "Jane <J>".into(),
                text: "is   this\nok?".into(),
            }),
            ..Default::default()
        };
        let body = message_body("19:c", &out, "8:orgid:me", "Me", "1");
        let content = body["content"].as_str().unwrap();
        assert!(content.starts_with(r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="1793037771848">"#));
        assert!(content.contains("<strong itemprop=\"mri\" itemid=\"8:orgid:x\">Jane &lt;J&gt;</strong>"));
        assert!(content.contains("<p itemprop=\"preview\">is this ok?</p></blockquote><p>yes</p>"));
        let refs: serde_json::Value = serde_json::from_str(body["properties"]["qtdMsgs"].as_str().unwrap()).unwrap();
        assert_eq!(refs[0]["messageId"], 1793037771848i64);
    }

    /// Shapes read live from `48:starred` (2026-11-19).
    #[test]
    fn starred_copies_and_hidden_star() {
        let saved: Message = serde_json::from_str(
            r#"{"id":"1754430199665","from":"x","properties":{"starred":{"@type":"http://schema.skype.com/StarredMessage",
                "creatorType":"person","messageId":"1754304760414","mri":"8:orgid:a","originalComposeTime":"2025-08-04T10:52:40.414Z",
                "parentMessageId":"1754304760414","threadId":"19:c@thread.tacv2"}}}"#,
        )
        .unwrap();
        let s = Starred::of(&saved).unwrap();
        assert_eq!((s.thread_id.as_str(), s.message_id.as_str(), s.mri.as_str()), ("19:c@thread.tacv2", "1754304760414", "8:orgid:a"));
        let old_unsave: Message =
            serde_json::from_str(r#"{"id":"1","from":"x","properties":{"starred":"{\"key\":\"isDeleted\",\"value\":\"true\"}"}}"#).unwrap();
        assert!(Starred::of(&old_unsave).is_none());
        let original: Message = serde_json::from_str(
            r#"{"id":"200","conversationid":"19:x@thread.v2","messagetype":"RichText/Html","content":"<p>hi</p>","imdisplayname":"Ann",
                "from":"https://x/contacts/8:orgid:a","composetime":"2026-11-19T10:00:00.000Z",
                "properties":{"emotions":[{"key":"star","users":[{"mri":"8:orgid:me"}]},{"key":"like","users":[{"mri":"8:orgid:b"}]}]}}"#,
        )
        .unwrap();
        assert!(original.is_saved("8:orgid:me") && !original.is_saved("8:orgid:b"));
        assert_eq!(original.reactions("8:orgid:me").iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["like"]);
        let body = starred_body(&original);
        let starred: Message = serde_json::from_value(body.clone()).unwrap();
        let s = Starred::of(&starred).unwrap();
        assert_eq!((s.thread_id.as_str(), s.message_id.as_str(), s.parent_message_id.as_str()), ("19:x@thread.v2", "200", "200"));
        assert_eq!((body["imdisplayname"].as_str(), body["content"].as_str()), (Some("Ann"), Some("<p>hi</p>")));
    }

    #[test]
    fn timestamp_format() {
        let t = super::chrono_like_now();
        assert_eq!(t.len(), 24, "{t}");
        assert!(t.starts_with("20") && t.ends_with('Z') && &t[10..11] == "T");
    }

    #[test]
    fn horizons_parsed_and_seen_by() {
        // Shape from a live 1:1 GET .../threads/{id}/consumptionhorizons (ids shortened).
        let body = serde_json::json!({"id": "19:a_b@unq.gbl.spaces", "version": "1", "consumptionhorizons": [
            {"id": "8:orgid:me", "consumptionhorizon": "1793636454682;1793636454930;692602697406832413", "messageVisibilityTime": 1},
            {"id": "8:orgid:bob", "consumptionhorizon": "1793636000000;1793637696305;1", "messageVisibilityTime": 1},
            {"id": "8:orgid:eve", "consumptionhorizon": "garbage"}]});
        let h = parse_horizons(&body);
        assert_eq!(h, vec![
            Horizon { mri: "8:orgid:me".into(), read_up_to: 1793636454682 },
            Horizon { mri: "8:orgid:bob".into(), read_up_to: 1793636000000 },
        ]);
        assert_eq!(seen_by(&h, "1793636000000", "me"), vec!["8:orgid:bob"]);
        assert_eq!(seen_by(&h, "1793635999999", "me"), vec!["8:orgid:bob"]);
        assert!(seen_by(&h, "1793636454682", "me").is_empty(), "never counts ourselves");
        assert!(seen_by(&h, "not-an-id", "me").is_empty());
        assert!(parse_horizons(&serde_json::json!({})).is_empty());
    }
}
