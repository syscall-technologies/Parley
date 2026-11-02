//! Activity feed: the `48:notifications` pseudo-conversation. Each message carries
//! `properties.activity` describing a mention, reply, reaction, new post, meeting…

use serde::Deserialize;
use serde_json::Value;

use crate::chat::{Message, reaction_emoji};

/// The feed's conversation id in chatsvc.
pub const FEED: &str = "48:notifications";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Raw {
    activity_type: String,
    activity_subtype: Option<String>,
    message_preview: Option<String>,
    #[serde(deserialize_with = "number_or_string")]
    source_message_id: String,
    #[serde(deserialize_with = "number_or_string")]
    source_reply_chain_id: String,
    source_thread_id: Option<String>,
    source_thread_topic: Option<String>,
    source_thread_type: Option<String>,
    source_user_id: Option<String>,
    source_user_im_display_name: Option<String>,
    activity_timestamp: Option<String>,
}

fn number_or_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s,
        _ => String::new(),
    })
}

/// What kind of activity (filters and the avatar badge).
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// Personal @mention.
    Mention,
    /// @team / @channel mention.
    GroupMention,
    /// Mention of a tag you're in.
    TagMention,
    /// Reaction with its key (e.g. `like`, `laugh`).
    Reaction(String),
    Reply,
    /// New post in a followed channel.
    Post,
    Meeting,
    Call,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    pub kind: Kind,
    /// Feed message id (newest = largest).
    pub id: String,
    pub actor: String,
    pub actor_mri: Option<String>,
    /// e.g. "mentioned you", "reacted 😆 to your message".
    pub summary: String,
    pub preview: String,
    /// Where it happened: channel/chat topic, if known.
    pub location: Option<String>,
    /// Conversation to open, and the message within it.
    pub thread_id: Option<String>,
    pub message_id: Option<String>,
    /// Channel thread (post) id, for replies.
    pub reply_chain_id: Option<String>,
    pub is_read: bool,
    pub at_ms: i64,
}

impl Activity {
    pub fn from_message(m: &Message) -> Option<Self> {
        let raw: Raw = match m.properties.get("activity")? {
            Value::String(s) => serde_json::from_str(s).ok()?,
            v => serde_json::from_value(v.clone()).ok()?,
        };
        let is_read = match m.properties.get("isread") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            _ => false,
        };
        let sub = raw.activity_subtype.as_deref().unwrap_or("");
        let summary = match raw.activity_type.as_str() {
            "mention" | "mentionInChat" => match sub {
                "team" => "mentioned your team".to_string(),
                "channel" => "mentioned the channel".to_string(),
                "tag" => "mentioned a tag you're in".to_string(),
                _ => "mentioned you".to_string(),
            },
            "reply" | "replyToReply" => "replied".to_string(),
            "reaction" | "reactionInChat" => format!("reacted {} to your message", reaction_emoji(sub)),
            "follow" if sub == "channelNewMessage" => "posted a new message".to_string(),
            "follow" => "new activity".to_string(),
            "msGraph" if sub.contains("MeetingCreated") => "invited you to a meeting".to_string(),
            "msGraph" if sub.contains("MeetingUpdated") => "updated a meeting".to_string(),
            "missedCall" | "callMissed" => "missed call".to_string(),
            other => other.to_string(),
        };
        let kind = match (raw.activity_type.as_str(), sub) {
            ("mention" | "mentionInChat", "tag") => Kind::TagMention,
            ("mention" | "mentionInChat", "team" | "channel") => Kind::GroupMention,
            ("mention" | "mentionInChat", _) => Kind::Mention,
            ("reaction" | "reactionInChat", key) => Kind::Reaction(key.to_string()),
            ("reply" | "replyToReply", _) => Kind::Reply,
            ("follow", _) => Kind::Post,
            ("msGraph", s) if s.contains("Meeting") => Kind::Meeting,
            ("missedCall" | "callMissed", _) => Kind::Call,
            _ => Kind::Other,
        };
        let nonempty = |s: Option<String>| s.filter(|s| !s.is_empty());
        let message_id = nonempty(Some(raw.source_message_id));
        Some(Activity {
            kind,
            id: m.id.clone(),
            actor: raw.source_user_im_display_name.or_else(|| m.display_name.clone()).unwrap_or_default(),
            actor_mri: raw.source_user_id,
            summary,
            preview: raw.message_preview.unwrap_or_default(),
            location: nonempty(raw.source_thread_topic),
            thread_id: nonempty(raw.source_thread_id),
            reply_chain_id: nonempty(Some(raw.source_reply_chain_id)).filter(|r| Some(r) != message_id.as_ref()),
            message_id,
            is_read,
            at_ms: m.arrival_ms(),
        })

    }
}

/// Teams' "Mark all as read" sets the feed's `consumptionHorizonBookmark` to `0;{ms};0`
/// without touching each item's `isread`: items that arrived before `ms` count as read.
pub fn read_before_ms(feed_properties: &Value) -> Option<i64> {
    let bookmark = feed_properties.get("consumptionHorizonBookmark")?.as_str()?;
    match bookmark.split(';').collect::<Vec<_>>()[..] {
        ["0", ms, _] => ms.parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_all_bookmark() {
        let p = serde_json::json!({"consumptionHorizonBookmark": "0;1793640303626;0", "consumptionhorizon": "1;2;3"});
        assert_eq!(read_before_ms(&p), Some(1793640303626));
        // A "mark as unread" bookmark points at a message: not a mark-all.
        assert_eq!(read_before_ms(&serde_json::json!({"consumptionHorizonBookmark": "17;18;19"})), None);
        assert_eq!(read_before_ms(&serde_json::json!({})), None);
    }

    fn msg(activity: Value, isread: Value) -> Message {
        Message {
            id: "1793374015551".into(),
            message_type: "Text".into(),
            properties: serde_json::json!({ "activity": activity, "isread": isread }),
            ..Default::default()
        }
    }

    #[test]
    fn channel_post() {
        let m = msg(
            serde_json::json!({"activityType":"follow","activitySubtype":"channelNewMessage","messagePreview":"Build fixed",
                "sourceMessageId":1793374015550i64,"sourceReplyChainId":1793374015550i64,"sourceThreadId":"19:c@thread.tacv2",
                "sourceThreadTopic":"CI/CD Infrastructure","sourceThreadType":"space","sourceUserImDisplayName":"Martin"}),
            Value::Bool(true),
        );
        let a = Activity::from_message(&m).unwrap();
        assert_eq!(a.actor, "Martin");
        assert_eq!(a.summary, "posted a new message");
        assert_eq!(a.thread_id.as_deref(), Some("19:c@thread.tacv2"));
        assert_eq!(a.message_id.as_deref(), Some("1793374015550"));
        assert_eq!(a.reply_chain_id, None);
        assert!(a.is_read);
    }

    #[test]
    fn reaction_and_mention_as_json_string() {
        let m = msg(Value::String(r#"{"activityType":"reactionInChat","activitySubtype":"laugh","sourceMessageId":"5"}"#.into()), Value::String("false".into()));
        let a = Activity::from_message(&m).unwrap();
        assert_eq!(a.summary, "reacted 😆 to your message");
        assert_eq!(a.kind, Kind::Reaction("laugh".into()));
        assert!(!a.is_read);
        let m = msg(serde_json::json!({"activityType":"mention","activitySubtype":"team"}), Value::Null);
        let a = Activity::from_message(&m).unwrap();
        assert_eq!((a.summary.as_str(), a.kind), ("mentioned your team", Kind::GroupMention));
    }
}
