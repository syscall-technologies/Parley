//! Notification Settings Service (NSS): per-channel notification choices
//! ("Manage notifications" on a channel). Chats use mute (`chat::set_muted`).

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session, auth};

/// Where a kind of activity shows up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delivery {
    BannerAndFeed,
    Feed,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelNotifications {
    pub all_new_posts: Delivery,
    pub include_replies: bool,
    pub channel_mentions: Delivery,
}

impl Default for ChannelNotifications {
    /// Teams' defaults (what an empty `{}` from the server means).
    fn default() -> Self {
        Self { all_new_posts: Delivery::Off, include_replies: false, channel_mentions: Delivery::BannerAndFeed }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Raw {
    all_new_posts: Option<Delivery>,
    include_replies: Option<bool>,
    channel_mentions: Option<Delivery>,
}

async fn url(session: &Session, team: &str, channel: &str) -> Result<(String, String)> {
    let skype = session.skype_token().await?;
    let mt = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let base = mt.replace("/api/mt/", "/api/nss/");
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let tenant = session.account().await.tenant;
    Ok((format!("{base}/v1/me/notificationSettings/team/{}/channel/{}?threadTenantId={tenant}", enc(team), enc(channel)), skype.token))
}

pub async fn get_channel(session: &Session, team: &str, channel: &str) -> Result<ChannelNotifications> {
    let (url, skype) = url(session, team, channel).await?;
    let resp = session.http().get(url).bearer_auth(session.access_token(auth::scope::SKYPE).await?).header("x-skypetoken", skype).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("nss get", status.as_u16(), resp.text().await?));
    }
    let raw: Raw = resp.json().await.unwrap_or_default();
    let d = ChannelNotifications::default();
    Ok(ChannelNotifications {
        all_new_posts: raw.all_new_posts.unwrap_or(d.all_new_posts),
        include_replies: raw.include_replies.unwrap_or(d.include_replies),
        channel_mentions: raw.channel_mentions.unwrap_or(d.channel_mentions),
    })
}

pub async fn set_channel(session: &Session, team: &str, channel: &str, settings: &ChannelNotifications) -> Result<()> {
    let (url, skype) = url(session, team, channel).await?;
    let resp = session
        .http()
        .post(url)
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", skype)
        .json(settings)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("nss set", status.as_u16(), resp.text().await?));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_matches_web_client() {
        let s = ChannelNotifications { all_new_posts: Delivery::Feed, ..Default::default() };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({"allNewPosts":"Feed","includeReplies":false,"channelMentions":"BannerAndFeed"})
        );
    }
}
