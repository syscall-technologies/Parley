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
