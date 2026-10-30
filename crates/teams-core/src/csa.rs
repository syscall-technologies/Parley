//! Chat Service Aggregator: the sidebar (teams, channels, chats) in one call.

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session, auth};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sidebar {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub teams: Vec<Team>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub chats: Vec<Chat>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Team {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub display_name: String,
    pub description: Option<String>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_archived: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_favorite: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub channels: Vec<Channel>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Channel {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub display_name: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_general: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_favorite: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_muted: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_archived: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_member: bool,
    pub channel_type: Option<i64>,
    pub last_message: Option<LastMessage>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Chat {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    pub title: Option<String>,
    /// `chat` or `meeting`.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub chat_type: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_one_on_one: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_read: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_muted: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub hidden: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_sticky: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub members: Vec<Member>,
    pub last_message: Option<LastMessage>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Member {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub mri: String,
    pub role: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LastMessage {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub message_type: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub content: String,
    pub im_display_name: Option<String>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub from: String,
    pub compose_time: Option<String>,
    pub original_arrival_time: Option<String>,
}

pub async fn sidebar(session: &Session) -> Result<Sidebar> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatSvcAggAfd").ok_or(Error::Other("no chatSvcAggAfd in regionGtms".into()))?;
    let resp = session
        .http()
        .get(format!("{base}/api/v3/teams/users/me?isPrefetch=false&enableMembershipSummary=true"))
        .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
        .header("x-skypetoken", &skype.token)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("csa sidebar", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shapes seen in real CSA responses: explicit nulls on non-optional fields.
    #[test]
    fn tolerates_nulls() {
        let json = r#"{
            "teams": [{"id": "19:t", "displayName": "T", "channels": [
                {"id": "19:c", "displayName": "General", "isGeneral": true, "channelType": 0, "lastMessage": null}]}],
            "chats": [{"id": "19:x", "title": null, "chatType": "chat", "isMuted": null, "members": [{"mri": "8:orgid:a", "role": "Admin"}],
                "lastMessage": {"id": null, "messageType": null, "content": null, "from": null, "imDisplayName": null}}],
            "users": null, "metadata": {}
        }"#;
        let sb: Sidebar = serde_json::from_str(json).unwrap();
        assert_eq!(sb.teams[0].channels[0].display_name, "General");
        assert!(!sb.chats[0].is_muted);
        assert_eq!(sb.chats[0].last_message.as_ref().unwrap().content, "");
    }
}
