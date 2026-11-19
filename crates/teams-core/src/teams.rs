//! Teams and channels beyond the sidebar: channel files and members (Microsoft Graph), and
//! finding, joining and leaving teams (middle tier, from the official client's bundle).

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session, auth};

/// A file or folder in a channel's SharePoint folder (Graph `driveItem`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DriveItem {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub name: String,
    pub size: Option<u64>,
    pub web_url: Option<String>,
    /// Present on folders.
    pub folder: Option<serde_json::Value>,
    pub last_modified_date_time: Option<String>,
    pub last_modified_by: Option<IdentitySet>,
    pub parent_reference: Option<ItemReference>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IdentitySet {
    pub user: Option<Identity>,
    pub application: Option<Identity>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Identity {
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ItemReference {
    pub drive_id: Option<String>,
}

impl DriveItem {
    pub fn is_folder(&self) -> bool {
        self.folder.is_some()
    }

    /// "Modified by" like Teams: the person, else the app (e.g. "SharePoint App").
    pub fn modified_by(&self) -> &str {
        let by = self.last_modified_by.as_ref();
        by.and_then(|b| b.user.as_ref()?.display_name.as_deref())
            .or_else(|| by.and_then(|b| b.application.as_ref()?.display_name.as_deref()))
            .unwrap_or_default()
    }
}

/// A channel or team member (Graph `aadUserConversationMember`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelMember {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub display_name: String,
    pub email: Option<String>,
    /// AAD object id; the MRI is `8:orgid:{user_id}`.
    pub user_id: Option<String>,
    /// `owner`, `guest`, or none for a member.
    #[serde(deserialize_with = "crate::de::null_default")]
    pub roles: Vec<String>,
}

impl ChannelMember {
    pub fn is_owner(&self) -> bool {
        self.roles.iter().any(|r| r == "owner")
    }
}

/// Owners first, then by name, like Teams' member list.
pub fn sort_members(members: &mut [ChannelMember]) {
    members.sort_by_key(|m| (!m.is_owner(), m.display_name.to_lowercase()));
}

/// A team from the "Join a team" gallery or its search.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TeamCard {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub group_id: String,
    #[serde(deserialize_with = "crate::de::null_default")]
    pub display_name: String,
    pub description: Option<String>,
    /// `Public` or `Private`.
    pub access_type: Option<String>,
    /// Only in the suggestions, not in search results.
    pub members_count: Option<u64>,
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

async fn graph_get<T: serde::de::DeserializeOwned>(session: &Session, url: &str) -> Result<T> {
    let resp = session.http().get(url).bearer_auth(session.access_token(auth::scope::GRAPH).await?).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("graph", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// Every page of a Graph collection.
async fn graph_list<T: serde::de::DeserializeOwned>(session: &Session, url: String) -> Result<Vec<T>> {
    let mut out = Vec::new();
    let mut next = Some(url);
    while let Some(url) = next {
        let page: Page<T> = graph_get(session, &url).await?;
        out.extend(page.value);
        next = page.next;
    }
    Ok(out)
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

/// The channel's root folder (its own SharePoint site for private and shared channels).
pub async fn files_folder(session: &Session, group_id: &str, channel_id: &str) -> Result<DriveItem> {
    graph_get(session, &format!("{GRAPH}/teams/{group_id}/channels/{}/filesFolder", enc(channel_id))).await
}

/// A folder's files and subfolders, folders first then by name (Teams' default order).
pub async fn children(session: &Session, drive_id: &str, item_id: &str) -> Result<Vec<DriveItem>> {
    let select = "id,name,size,webUrl,folder,lastModifiedDateTime,lastModifiedBy,parentReference";
    let mut items: Vec<DriveItem> = graph_list(session, format!("{GRAPH}/drives/{drive_id}/items/{item_id}/children?$select={select}&$top=200")).await?;
    items.sort_by_key(|i| (!i.is_folder(), i.name.to_lowercase()));
    Ok(items)
}

/// A file's content. Graph answers with a redirect to a pre-authenticated SharePoint URL;
/// reqwest follows it and drops the bearer token on the way (another host).
pub async fn download(session: &Session, drive_id: &str, item_id: &str) -> Result<Vec<u8>> {
    let url = format!("{GRAPH}/drives/{drive_id}/items/{item_id}/content");
    let resp = session.http().get(url).bearer_auth(session.access_token(auth::scope::GRAPH).await?).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("graph download", status.as_u16(), resp.text().await?));
    }
    Ok(resp.bytes().await?.to_vec())
}

/// Members of a channel; for a team, its General channel's.
pub async fn channel_members(session: &Session, group_id: &str, channel_id: &str) -> Result<Vec<ChannelMember>> {
    let mut members = graph_list(session, format!("{GRAPH}/teams/{group_id}/channels/{}/members", enc(channel_id))).await?;
    sort_members(&mut members);
    Ok(members)
}

/// Middle tier request (`{middleTier}/beta/...`), same auth as profiles.
async fn mt(session: &Session, method: reqwest::Method, path: &str, body: Option<serde_json::Value>) -> Result<String> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let mut req = session
        .http()
        .request(method, format!("{base}{path}"))
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", &skype.token);
    if let Some(body) = body {
        req = req.json(&body);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(Error::Status("mt teams", status.as_u16(), text));
    }
    Ok(text)
}

fn cards(text: &str) -> Result<Vec<TeamCard>> {
    Ok(serde_json::from_str::<Page<TeamCard>>(text)?.value)
}

/// Teams suggested in "Join a team" (public teams, those with colleagues first).
pub async fn suggested(session: &Session) -> Result<Vec<TeamCard>> {
    cards(&mt(session, reqwest::Method::GET, "/beta/teams/suggested?accessType=All&enableFallback=true", None).await?)
}

/// Searches joinable teams by name.
pub async fn find(session: &Session, keywords: &str) -> Result<Vec<TeamCard>> {
    let path = format!("/beta/teams/find?keywords={}&accessType=All&enableKeywordSearch=false&top=100&skipToken=", enc(keywords));
    cards(&mt(session, reqwest::Method::GET, &path, None).await?)
}

/// Joins a public team (or asks to join a private one). Not run live.
pub async fn join(session: &Session, group_id: &str) -> Result<()> {
    mt(session, reqwest::Method::POST, &format!("/beta/teams/joinRequest/{group_id}"), None).await.map(drop)
}

/// What joining with a code did.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JoinedByCode {
    /// The team's thread id (its General channel).
    pub skype_thread_id: Option<String>,
    /// A private team's owner must approve first.
    pub is_team_owner_approval_required: bool,
}

/// Joins with a team code (the body is the code as a JSON string). Not run live.
pub async fn join_by_code(session: &Session, code: &str) -> Result<JoinedByCode> {
    let text = mt(session, reqwest::Method::POST, "/beta/teams/joinByCode?restrictJoinToPublicTeam=false", Some(code.trim().into())).await?;
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

/// The body of a leave: our membership update on the team.
pub fn leave_body(group_id: &str, my_mri: &str) -> serde_json::Value {
    serde_json::json!({"userMri": my_mri, "updateType": "DemotedAndLeft", "groupId": group_id})
}

/// Leaves a team (`team_id` is its thread id). Not run live.
pub async fn leave(session: &Session, team_id: &str, group_id: &str, my_mri: &str) -> Result<()> {
    mt(session, reqwest::Method::PUT, &format!("/beta/teams/{}/members", enc(team_id)), Some(leave_body(group_id, my_mri))).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live shapes (2026-11-19), anonymised.
    #[test]
    fn files_sorted_folders_first_with_modified_by() {
        let page: Page<DriveItem> = serde_json::from_str(
            r#"{"value":[
                {"id":"2","name":"b.png","size":83831,"webUrl":"https://x.sharepoint.com/sites/s/Shared%20Documents/b.png",
                 "file":{"mimeType":"image/png"},"lastModifiedDateTime":"2026-04-30T11:47:42Z",
                 "lastModifiedBy":{"application":{"displayName":"Microsoft Teams"},"user":{"displayName":"Jane Doe","email":"j@x"}}},
                {"id":"1","name":"Channel","size":0,"folder":{"childCount":0},
                 "lastModifiedBy":{"application":{"displayName":"Microsoft Teams - Teams And Channels Service"},"user":{"displayName":"SharePoint App"}}},
                {"id":"3","name":"A.txt","lastModifiedBy":{"application":{"displayName":"Workflows"}}}]}"#,
        )
        .unwrap();
        let mut items = page.value;
        items.sort_by_key(|i| (!i.is_folder(), i.name.to_lowercase()));
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Channel", "A.txt", "b.png"]);
        assert_eq!(items[0].modified_by(), "SharePoint App");
        assert_eq!(items[1].modified_by(), "Workflows", "no user: the app");
        assert_eq!(items[2].modified_by(), "Jane Doe");
    }

    #[test]
    fn members_owners_first() {
        let page: Page<ChannelMember> = serde_json::from_str(
            r##"{"@odata.count":3,"value":[
                {"@odata.type":"#microsoft.graph.aadUserConversationMember","displayName":"Zoe","roles":[],"userId":"z"},
                {"displayName":"Bob","roles":["owner"],"userId":"b"},
                {"displayName":"alice","roles":["guest"],"userId":"a"}]}"##,
        )
        .unwrap();
        let mut members = page.value;
        sort_members(&mut members);
        assert_eq!(members.iter().map(|m| m.display_name.as_str()).collect::<Vec<_>>(), ["Bob", "alice", "Zoe"]);
        assert!(page.next.is_none());
    }

    #[test]
    fn team_cards_from_suggested_and_find() {
        let suggested = cards(
            r#"{"type":"…SuggestedTeam","value":[{"accessType":"Public","description":"Docker CoP","displayName":"CoP - Docker",
                "groupId":"g1","membersCount":14,"relevantMembers":[{"smtpAddress":"a@x"}]}]}"#,
        )
        .unwrap();
        assert_eq!((suggested[0].display_name.as_str(), suggested[0].members_count), ("CoP - Docker", Some(14)));
        let found = cards(r#"{"type":"…SearchTeam","value":[{"accessType":"Public","description":null,"displayName":"CoP - AI","groupId":"g2"}]}"#).unwrap();
        assert_eq!((found[0].group_id.as_str(), found[0].members_count), ("g2", None));
    }

    #[test]
    fn leave_is_a_membership_update() {
        assert_eq!(
            leave_body("g", "8:orgid:me"),
            serde_json::json!({"userMri": "8:orgid:me", "updateType": "DemotedAndLeft", "groupId": "g"})
        );
        let joined: JoinedByCode = serde_json::from_str(r#"{"skypeThreadId":"19:t@thread.tacv2","siteInfo":{"groupId":"g"},"isTeamOwnerApprovalRequired":false}"#).unwrap();
        assert_eq!(joined.skype_thread_id.as_deref(), Some("19:t@thread.tacv2"));
    }
}
