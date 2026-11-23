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
    /// `48:` streams: notes to self (`48:notes`), annotations, notifications. Chat-shaped.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub private_feeds: Vec<Chat>,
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
    /// Expanded in the chat list (synced across clients).
    pub is_expanded: Option<bool>,
    /// Deleted sections stay in responses as tombstones.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_deleted: bool,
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

impl ConversationFolders {
    /// Live folders (deleted ones are kept by the server as tombstones).
    pub fn live(&self) -> impl Iterator<Item = &Folder> {
        self.conversation_folders.iter().filter(|f| !f.is_deleted)
    }

    /// Applies a folder-change response: it can hold only the changed folders.
    pub fn merge(&mut self, update: ConversationFolders) {
        if update.folder_hierarchy_version.is_some() {
            self.folder_hierarchy_version = update.folder_hierarchy_version;
        }
        for folder in update.conversation_folders {
            match self.conversation_folders.iter_mut().find(|f| f.id == folder.id) {
                Some(existing) => *existing = folder,
                None => self.conversation_folders.push(folder),
            }
        }
    }
}

impl Sidebar {
    pub fn favorites_folder(&self) -> Option<&Folder> {
        self.conversation_folders.as_ref()?.live().find(|f| f.folder_type == "Favorites")
    }

    /// Pinned items, in the user's order.
    pub fn favorites(&self) -> &[FolderItem] {
        self.conversation_folders
            .as_ref()
            .and_then(|f| f.live().find(|f| f.folder_type == "Favorites"))
            .map(|f| f.conversation_folder_items.as_slice())
            .unwrap_or_default()
    }

    /// Whether `id` is a channel (or a team, i.e. its General channel). Uses the sidebar,
    /// not the id format: older teams have `@thread.skype` channel ids.
    pub fn is_channel(&self, id: &str) -> bool {
        self.channel(id).is_some()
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
    /// 1 private, 3 public (Teams' `TeamAccessType` order: None, Private, Secret, Public…).
    pub access_type: Option<i64>,
    /// `admin` (an owner) or `user`.
    pub member_role_string: Option<String>,
    pub membership_summary: Option<MembershipSummary>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MembershipSummary {
    pub total_member_count: Option<u64>,
}

/// Standard, private (lock icon) or shared (shared icon) channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    Standard,
    Private,
    Shared,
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
    /// 0 standard, 1 private; shared channels came with 1 and `isShared` (live, 2026-11-19).
    pub channel_type: Option<i64>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_shared: bool,
    pub description: Option<String>,
    pub last_message: Option<LastMessage>,
}

impl Channel {
    pub fn kind(&self) -> ChannelKind {
        match self.channel_type {
            _ if self.is_shared => ChannelKind::Shared,
            Some(1) => ChannelKind::Private,
            Some(2) => ChannelKind::Shared,
            _ => ChannelKind::Standard,
        }
    }

    /// Shown in the Teams tree: `isMember` is false for channels the user hid (Teams' "Hide"),
    /// and General can't be hidden.
    pub fn is_shown(&self) -> bool {
        !self.is_archived && (self.is_member || self.is_general)
    }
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
    /// When we last hid the chat (Teams' Hide, `unpinnedTime`); see `hidden_by_me`.
    pub hidden_time: Option<String>,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_sticky: bool,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub members: Vec<Member>,
    pub last_message: Option<LastMessage>,
    /// Meeting chats: the meeting's join link (`meetingJoinUrl`).
    pub meeting_information: Option<MeetingInformation>,
}

impl Chat {
    /// Hidden with Teams' Hide and no message since (a new message brings it back).
    pub fn hidden_by_me(&self) -> bool {
        let time = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
        let Some(hidden) = self.hidden_time.as_deref().and_then(time) else { return false };
        let last = self.last_message.as_ref().and_then(|m| m.original_arrival_time.as_deref().or(m.compose_time.as_deref())).and_then(time);
        last.is_none_or(|last| last <= hidden)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MeetingInformation {
    pub meeting_join_url: Option<String>,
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
    fn meeting_chat_join_url() {
        let json = r#"{"chats": [
            {"id": "19:meeting_a@thread.v2", "chatType": "meeting", "meetingInformation": {"meetingJoinUrl": "https://teams.microsoft.com/l/meetup-join/a", "isCancelled": false}},
            {"id": "19:meeting_b@thread.v2", "chatType": "meeting", "meetingInformation": null}]}"#;
        let sb: Sidebar = serde_json::from_str(json).unwrap();
        let url = |i: usize| sb.chats[i].meeting_information.as_ref().and_then(|m| m.meeting_join_url.clone());
        assert_eq!(url(0).as_deref(), Some("https://teams.microsoft.com/l/meetup-join/a"));
        assert_eq!(url(1), None);
    }

    /// Live shape (2026-11-23): notes to self is a private feed, not a chat.
    #[test]
    fn notes_private_feed() {
        let json = r#"{"chats": [], "privateFeeds": [{"id": "48:notes", "threadType": "streamofnotes",
            "lastMessage": {"id": "1795442288050", "messageType": "RichText/Html", "content": "",
                "originalArrivalTime": "2026-11-23T13:58:08.0500000Z"},
            "members": [{"mri": "8:orgid:me", "role": "Admin"}]}]}"#;
        let sb: Sidebar = serde_json::from_str(json).unwrap();
        let notes = &sb.private_feeds[0];
        assert_eq!(notes.id, "48:notes");
        assert_eq!(notes.last_message.as_ref().unwrap().original_arrival_time.as_deref(), Some("2026-11-23T13:58:08.0500000Z"));
        assert_eq!(notes.members[0].mri, "8:orgid:me");
    }

    #[test]
    fn folders_merge_and_tombstones() {
        let mut f: ConversationFolders = serde_json::from_str(
            r#"{"folderHierarchyVersion":1,"conversationFolders":[{"id":"fav","name":"Favorites","folderType":"Favorites"},
                {"id":"old","name":"Gone","folderType":"UserCreated","isDeleted":true}]}"#,
        )
        .unwrap();
        assert_eq!(f.live().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["fav"]);
        let update: ConversationFolders =
            serde_json::from_str(r#"{"folderHierarchyVersion":2,"conversationFolders":[{"id":"new","name":"Ops","folderType":"UserCreated"}]}"#)
                .unwrap();
        f.merge(update);
        assert_eq!(f.folder_hierarchy_version, Some(2));
        assert_eq!(f.live().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Favorites", "Ops"]);
    }

    #[test]
    fn hidden_until_the_next_message() {
        let chat = |hidden: Option<&str>, last: &str| Chat {
            hidden_time: hidden.map(str::to_string),
            last_message: Some(LastMessage { original_arrival_time: Some(last.into()), ..Default::default() }),
            ..Default::default()
        };
        assert!(!chat(None, "2026-11-19T10:00:00.0000000Z").hidden_by_me());
        assert!(chat(Some("2026-11-19T12:16:27.4570000Z"), "2026-11-19T10:00:00.0000000Z").hidden_by_me());
        assert!(!chat(Some("2026-11-19T12:16:27.4570000Z"), "2026-11-19T12:20:00.1230000Z").hidden_by_me(), "a new message brings it back");
    }

    #[test]
    fn pinbar_messages_and_bodies() {
        let bar: Pinbar = serde_json::from_str(
            r#"{"pinBarId":"19:x@thread.v2","children":[
                {"pinBarItemId":"tab1","type":"tab","displayName":"Wiki"},
                {"pinBarItemId":"p1","type":"pinmsg","pinnedMessageProperties":{"messageId":"100","rootMessageId":"100","pinnedDateTime":"1795091004167"}},
                {"pinBarItemId":"p2","type":"pinmsg","pinnedMessageProperties":{"messageId":200,"pinnedDateTime":1795091005000}}]}"#,
        )
        .unwrap();
        assert_eq!(bar.pinned_messages(), ["200", "100"]);
        let add = pin_body(&bar, "19:x@thread.v2", "300", true);
        assert_eq!((add["pinbarItemId"].as_str(), add["pinbarOperation"].as_str()), (Some("300"), Some("add")));
        assert_eq!(add["pinbarItemPosition"], 3);
        assert_eq!(add["pinnedMessageProperties"]["rootMessageId"], "300");
        let remove = pin_body(&bar, "19:x@thread.v2", "100", false);
        assert_eq!((remove["pinbarItemId"].as_str(), remove["pinbarOperation"].as_str()), (Some("p1"), Some("remove")));
        assert!(remove.get("pinbarItemPosition").is_none());
        let empty: Pinbar = serde_json::from_str(r#"{"children":[],"pinBarId":"48:notes"}"#).unwrap();
        assert!(empty.pinned_messages().is_empty());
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

    /// Live shapes (2026-11-19), trimmed.
    #[test]
    fn channel_kinds_and_hidden_channels() {
        let sb: Sidebar = serde_json::from_str(
            r#"{"teams":[{"id":"19:t","displayName":"T","accessType":3,"memberRoleString":"user",
                "membershipSummary":{"adminRoleCount":4,"totalMemberCount":68},"channels":[
                {"id":"19:t","displayName":"General","isGeneral":true,"channelType":0,"isShared":false,"isMember":false},
                {"id":"19:p","displayName":"DevOps Positions","channelType":1,"isShared":false,"threadSubType":"PrivateChannel","isMember":true},
                {"id":"19:s","displayName":"Sports Club","channelType":1,"isShared":true,"threadSubType":"","isMember":true},
                {"id":"19:h","displayName":"Strong Viking Run","channelType":0,"isShared":false,"isMember":false},
                {"id":"19:a","displayName":"Old","channelType":0,"isMember":true,"isArchived":true}]}]}"#,
        )
        .unwrap();
        let t = &sb.teams[0];
        let kinds: Vec<_> = t.channels.iter().map(Channel::kind).collect();
        assert_eq!(kinds[..3], [ChannelKind::Standard, ChannelKind::Private, ChannelKind::Shared]);
        let shown: Vec<_> = t.channels.iter().filter(|c| c.is_shown()).map(|c| c.display_name.as_str()).collect();
        assert_eq!(shown, ["General", "DevOps Positions", "Sports Club"]);
        assert_eq!(t.membership_summary.as_ref().and_then(|m| m.total_member_count), Some(68));
    }

    #[test]
    fn channels_known_by_sidebar_not_id_suffix() {
        let sb: Sidebar = serde_json::from_str(
            r#"{"teams":[{"id":"19:old@thread.skype","displayName":"Old team","channels":[
                {"id":"19:old@thread.skype","displayName":"General","isGeneral":true},
                {"id":"19:ops@thread.skype","displayName":"Ops"}]}]}"#,
        )
        .unwrap();
        assert!(sb.is_channel("19:ops@thread.skype"));
        assert!(sb.is_channel("19:old@thread.skype"));
        assert!(!sb.is_channel("19:groupchat@thread.v2"));
    }
}

/// A chat's pin bar (`GET chats/{id}/pinbar`): pinned messages and tabs, oldest first.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pinbar {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub pin_bar_id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub children: Vec<PinbarItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PinbarItem {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub pin_bar_item_id: String,
    /// `pinmsg` for a pinned message; tabs and folders otherwise.
    #[serde(rename = "type", deserialize_with = "crate::de::null_default")]
    pub kind: String,
    pub pinned_message_properties: Option<PinnedMessage>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PinnedMessage {
    #[serde(deserialize_with = "crate::de::number_or_string")]
    pub message_id: String,
    /// Unix ms, as a string (seen live 2026-11-19).
    #[serde(deserialize_with = "crate::de::number_or_string")]
    pub pinned_date_time: String,
}

impl Pinbar {
    /// Pinned message ids, newest pin first (Teams' banner shows the newest).
    pub fn pinned_messages(&self) -> Vec<String> {
        let mut pins: Vec<_> = self
            .children
            .iter()
            .filter(|i| i.kind == "pinmsg")
            .filter_map(|i| i.pinned_message_properties.as_ref())
            .filter(|p| !p.message_id.is_empty())
            .collect();
        pins.sort_by_key(|p| std::cmp::Reverse(p.pinned_date_time.parse::<i64>().unwrap_or(0)));
        pins.into_iter().map(|p| p.message_id.clone()).collect()
    }

    fn item(&self, message_id: &str) -> Option<&PinbarItem> {
        self.children.iter().find(|i| i.pinned_message_properties.as_ref().is_some_and(|p| p.message_id == message_id))
    }
}

async fn pinbar_request(session: &Session, method: reqwest::Method, chat_id: &str, body: Option<serde_json::Value>) -> Result<String> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatSvcAggAfd").ok_or(Error::Other("no chatSvcAggAfd in regionGtms".into()))?;
    let id: String = url::form_urlencoded::byte_serialize(chat_id.as_bytes()).collect();
    let mut req = session
        .http()
        .request(method, format!("{base}/api/v1/chats/{id}/pinbar"))
        .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
        .header("x-skypetoken", &skype.token);
    if let Some(body) = body {
        req = req.json(&body);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(Error::Status("csa pinbar", status.as_u16(), text));
    }
    Ok(text)
}

pub async fn pinbar(session: &Session, chat_id: &str) -> Result<Pinbar> {
    Ok(serde_json::from_str(&pinbar_request(session, reqwest::Method::GET, chat_id, None).await?)?)
}

/// Pins a message in a chat (for everyone in it, like Teams), or unpins it. Same bodies as
/// the web client's `createChatPinbarItem` / `deleteChatPinbarItem`.
pub async fn set_message_pinned(session: &Session, chat_id: &str, message_id: &str, pin: bool) -> Result<()> {
    let bar = pinbar(session, chat_id).await?;
    let body = pin_body(&bar, chat_id, message_id, pin);
    let method = if pin { reqwest::Method::POST } else { reqwest::Method::DELETE };
    pinbar_request(session, method, chat_id, Some(body)).await.map(drop)
}

fn pin_body(bar: &Pinbar, chat_id: &str, message_id: &str, pin: bool) -> serde_json::Value {
    let pin_bar_id = if bar.pin_bar_id.is_empty() { chat_id } else { &bar.pin_bar_id };
    let item = bar.item(message_id);
    let mut body = serde_json::json!({
        "pinbarId": pin_bar_id,
        "pinbarItemType": "pinmsg",
        "pinbarItemId": item.map_or(message_id, |i| &i.pin_bar_item_id),
        "pinbarOperation": if pin { "add" } else { "remove" },
        "pinnedMessageProperties": {"messageId": message_id, "rootMessageId": message_id},
    });
    if pin {
        body["pinbarParentItemId"] = "".into();
        body["pinbarItemPosition"] = bar.children.len().into();
    }
    body
}

/// Pins (`pin = true`) or unpins a chat/channel in the Favorites folder.
/// Returns the folders as updated by the server (with the new version).
pub async fn set_pinned(session: &Session, folders: &ConversationFolders, conversation_id: &str, pin: bool) -> Result<ConversationFolders> {
    let favorites = folders
        .conversation_folders
        .iter()
        .find(|f| f.folder_type == "Favorites")
        .ok_or(Error::Other("no Favorites folder".into()))?
        .id
        .clone();
    let (from, to) = if pin { (None, Some(favorites.as_str())) } else { (Some(favorites.as_str()), None) };
    move_item(session, folders, conversation_id, from, to).await
}

/// Moves a chat/channel between sections (folder ids); `None` = not in a section ("Chats").
pub async fn move_item(
    session: &Session,
    folders: &ConversationFolders,
    conversation_id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<ConversationFolders> {
    // Same order as the web client: add to the new folder, then remove from the old one.
    let mut actions = Vec::new();
    if let Some(t) = to {
        actions.push(serde_json::json!({"action": "AddItem", "folderId": t, "itemId": conversation_id}));
    }
    if let Some(f) = from {
        actions.push(serde_json::json!({"action": "RemoveItem", "folderId": f, "itemId": conversation_id}));
    }
    folders_request(session, reqwest::Method::POST, None, folders, serde_json::json!({ "actions": actions })).await
}

/// Creates a section (custom folder).
pub async fn add_folder(session: &Session, folders: &ConversationFolders, name: &str) -> Result<ConversationFolders> {
    folders_request(session, reqwest::Method::POST, None, folders, serde_json::json!({"folderName": name, "actions": [{"action": "AddFolder"}]})).await
}

pub async fn rename_folder(session: &Session, folders: &ConversationFolders, folder_id: &str, name: &str) -> Result<ConversationFolders> {
    folders_request(session, reqwest::Method::PUT, Some(folder_id), folders, serde_json::json!({"folderName": name, "emojiMetadataId": ""})).await
}

pub async fn delete_folder(session: &Session, folders: &ConversationFolders, folder_id: &str) -> Result<ConversationFolders> {
    folders_request(session, reqwest::Method::DELETE, Some(folder_id), folders, serde_json::json!({})).await
}

/// Collapsed/expanded state of a section, synced across Teams clients.
pub async fn set_folder_expanded(session: &Session, folders: &ConversationFolders, folder_id: &str, expanded: bool) -> Result<ConversationFolders> {
    folders_request(session, reqwest::Method::PUT, Some(folder_id), folders, serde_json::json!({"isExpanded": expanded})).await
}

/// New order of a section's items (drag and drop); must list all of them.
pub async fn reorder_folder(session: &Session, folders: &ConversationFolders, folder_id: &str, order: &[String]) -> Result<ConversationFolders> {
    folders_request(
        session,
        reqwest::Method::POST,
        None,
        folders,
        serde_json::json!({"actions": [{"action": "ReorderItems", "folderId": folder_id, "newItemsOrder": order}]}),
    )
    .await
}

/// All folder changes: current `folderHierarchyVersion` + the change; returns the new folders.
async fn folders_request(
    session: &Session,
    method: reqwest::Method,
    folder_id: Option<&str>,
    folders: &ConversationFolders,
    change: serde_json::Value,
) -> Result<ConversationFolders> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatSvcAggAfd").ok_or(Error::Other("no chatSvcAggAfd in regionGtms".into()))?;
    let mut body = serde_json::json!({
        "folderHierarchyVersion": folders.folder_hierarchy_version.unwrap_or(0),
        "supportsAdditionalSystemGeneratedFolders": true,
        "supportsSliceItems": true,
    });
    if let (Some(b), Some(c)) = (body.as_object_mut(), change.as_object()) {
        b.extend(c.clone());
    }
    let path = match folder_id {
        Some(id) => format!("/api/v1/teams/users/me/conversationFolders/{}", url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()),
        None => "/api/v1/teams/users/me/conversationFolders".into(),
    };
    let resp = session
        .http()
        .request(method, format!("{base}{path}?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true"))
        .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
        .header("x-skypetoken", &skype.token)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(Error::Status("csa folders", status.as_u16(), text));
    }
    // Errors can also come back as 200 with an `error` object.
    let value: serde_json::Value = if text.trim().is_empty() { serde_json::Value::Null } else { serde_json::from_str(&text)? };
    if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
        return Err(Error::Status("csa folders", status.as_u16(), err.to_string()));
    }
    log::debug!("csa folders response: {text}");
    Ok(serde_json::from_value(value).unwrap_or_default())
}
