//! chatsvc: message history and incremental sync.

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session};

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
    #[serde(deserialize_with = "crate::de::null_default")]
    pub properties: serde_json::Value,
}

impl Message {
    pub fn sender_mri(&self) -> &str {
        self.from.rsplit('/').next().unwrap_or(&self.from)
    }

    pub fn arrival_ms(&self) -> i64 {
        self.id.parse().unwrap_or(0)
    }

    pub fn is_deleted(&self) -> bool {
        self.properties.get("deletetime").is_some()
    }

    pub fn is_edited(&self) -> bool {
        self.properties.get("edittime").is_some()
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

/// Sends an HTML message (`<p>…</p>`) and returns the server message id.
/// Body mirrors the web client's (see docs/protocol.md).
pub async fn send_html(session: &Session, conversation_id: &str, html: &str) -> Result<String> {
    let skype = session.skype_token().await?;
    let account = session.account().await;
    let base = skype.gtms("chatService").ok_or(Error::Other("no chatService in regionGtms".into()))?;
    let me = format!("8:orgid:{}", account.oid);
    let now = chrono_like_now();
    let body = serde_json::json!({
        "id": "-1",
        "type": "Message",
        "conversationid": conversation_id,
        "conversationLink": format!("blah/{conversation_id}"),
        "from": me,
        "fromUserId": me,
        "composetime": now,
        "originalarrivaltime": now,
        "content": html,
        "messagetype": "RichText/Html",
        "contenttype": "Text",
        "imdisplayname": account.name,
        "clientmessageid": rand::random::<u64>().to_string(),
        "callId": "",
        "state": 0,
        "version": "0",
        "amsreferences": [],
        "properties": {"importance": "", "subject": "", "title": "", "cards": "[]", "links": "[]",
                       "mentions": "[]", "onbehalfof": null, "files": "[]", "policyViolation": null,
                       "formatVariant": "TEAMS"},
        "crossPostChannels": [],
    });
    let resp = session
        .http()
        .post(format!("{base}/v1/users/ME/conversations/{}/messages", encode(conversation_id)))
        .header("Authentication", format!("skypetoken={}", skype.token))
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

/// ISO-8601 UTC timestamp with milliseconds, e.g. `2026-10-30T13:56:00.393Z`.
fn chrono_like_now() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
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
    #[test]
    fn timestamp_format() {
        let t = super::chrono_like_now();
        assert_eq!(t.len(), 24, "{t}");
        assert!(t.starts_with("20") && t.ends_with('Z') && &t[10..11] == "T");
    }
}
