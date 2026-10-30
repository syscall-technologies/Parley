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
    /// New Teams' chat list layout: a Favorites folder (pinned items, user order)
    /// plus dynamic folders (RecentChats = every chat by recency).
    pub conversation_folders: Option<ConversationFolders>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConversationFolders {
    /// Optimistic-concurrency version; every folder change must send the current one.
    pub folder_hierarchy_version: Option<i64>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub conversation_folders: Vec<Folder>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Folder {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub name: String,
    /// `Favorites`, `RecentChats`, `TeamsAndChannels`, or a custom folder.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub folder_type: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub conversation_folder_items: Vec<FolderItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderItem {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub conversation_id: String,
    /// `chat`, `meeting`, `topic` (channel), `space` (team), `streamofnotes` (notes to self).
    #[serde(deserialize_with = "crate::de::null_default")]
    pub thread_type: String,
}

impl Team {
    pub fn group_id(&self) -> Option<&str> {
        self.channels.iter().find_map(|c| c.group_id.as_deref()).filter(|g| !g.is_empty())
    }
}

impl Sidebar {
    pub fn favorites_folder(&self) -> Option<&Folder> {
        self.conversation_folders.as_ref()?.conversation_folders.iter().find(|f| f.folder_type == "Favorites")
    }

    /// Pinned items, in the user's order.
    pub fn favorites(&self) -> &[FolderItem] {
        self.conversation_folders
            .as_ref()
            .and_then(|f| f.conversation_folders.iter().find(|f| f.folder_type == "Favorites"))
            .map(|f| f.conversation_folder_items.as_slice())
            .unwrap_or_default()
    }

    /// (team, channel) for a channel id, or a team's id (its General channel).
    pub fn channel(&self, id: &str) -> Option<(&Team, &Channel)> {
        self.teams.iter().find_map(|t| {
            t.channels.iter().find(|c| c.id == id).or_else(|| (t.id == id).then(|| t.channels.iter().find(|c| c.is_general)).flatten()).map(|c| (t, c))
        })
    }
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
    /// The team's AAD group id (same on every channel of a team).
    pub group_id: Option<String>,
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
        assert!(sb.favorites().is_empty());
        assert!(!sb.chats[0].is_muted);
        assert_eq!(sb.chats[0].last_message.as_ref().unwrap().content, "");
    }

    #[test]
    fn favorites_folder_and_channel_lookup() {
        let json = r#"{"teams":[{"id":"19:team@thread.tacv2","displayName":"T","channels":[
                {"id":"19:team@thread.tacv2","displayName":"General","isGeneral":true},
                {"id":"19:c@thread.tacv2","displayName":"Ops"}]}],
            "chats":[],
            "conversationFolders":{"conversationFolders":[
                {"name":"Favorites","folderType":"Favorites","conversationFolderItems":[
                    {"conversationId":"48:notes","threadType":"streamofnotes"},
                    {"conversationId":"19:c@thread.tacv2","threadType":"topic"}]},
                {"name":"RecentChats","folderType":"RecentChats","conversationFolderItems":[]}]}}"#;
        let sb: Sidebar = serde_json::from_str(json).unwrap();
        let fav: Vec<_> = sb.favorites().iter().map(|i| i.thread_type.as_str()).collect();
        assert_eq!(fav, ["streamofnotes", "topic"]);
        assert_eq!(sb.channel("19:c@thread.tacv2").unwrap().1.display_name, "Ops");
        assert_eq!(sb.channel("19:team@thread.tacv2").unwrap().1.display_name, "General");
    }
}

/// Pins (`pin = true`) or unpins a chat/channel in the Favorites folder.
/// Returns the folders as updated by the server (with the new version).
pub async fn set_pinned(session: &Session, folders: &ConversationFolders, conversation_id: &str, pin: bool) -> Result<ConversationFolders> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatSvcAggAfd").ok_or(Error::Other("no chatSvcAggAfd in regionGtms".into()))?;
    let folder = folders
        .conversation_folders
        .iter()
        .find(|f| f.folder_type == "Favorites")
        .ok_or(Error::Other("no Favorites folder".into()))?;
    let body = serde_json::json!({
        "folderHierarchyVersion": folders.folder_hierarchy_version.unwrap_or(0),
        "supportsAdditionalSystemGeneratedFolders": true,
        "supportsSliceItems": true,
        "actions": [{"action": if pin { "AddItem" } else { "RemoveItem" }, "folderId": folder.id, "itemId": conversation_id}],
    });
    let resp = session
        .http()
        .post(format!("{base}/api/v1/teams/users/me/conversationFolders?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true"))
        .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
        .header("x-skypetoken", &skype.token)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("csa folders", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}
