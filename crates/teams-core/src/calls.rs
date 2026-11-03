//! Call history: the `48:calllogs` pseudo-conversation. Each message carries
//! `properties.call-log`, a JSON string describing one call (see docs/protocol.md).

use serde::Deserialize;
use serde_json::Value;

use crate::chat::Message;

/// The call history's conversation id in chatsvc.
pub const CALL_LOGS: &str = "48:calllogs";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Raw {
    start_time: Option<String>,
    connect_time: Option<String>,
    end_time: Option<String>,
    call_direction: String,
    call_type: String,
    call_state: String,
    call_id: String,
    originator_participant: Option<RawParticipant>,
    target_participant: Option<RawParticipant>,
    participants: Option<Vec<String>>,
    participant_list: Option<Vec<RawParticipant>>,
    thread_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawParticipant {
    id: String,
    display_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CallKind {
    OneOnOne,
    /// Several people, or a call started from a group chat.
    Group,
    Meeting,
    /// A phone number (PSTN) took part.
    Phone,
}

/// `callState`: `accepted`, `missed` or `declined`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Answered,
    Missed,
    Declined,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Party {
    pub mri: String,
    /// Only sometimes in the log (usually just the originator's); resolve the rest by MRI.
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallLog {
    /// Log message id (newest = largest).
    pub id: String,
    pub call_id: String,
    pub direction: Direction,
    pub kind: CallKind,
    pub outcome: Outcome,
    /// Everyone on the call except me, originator first. Bots and services are left out.
    pub others: Vec<Party>,
    /// Group chat or meeting the call belonged to, if any.
    pub thread_id: Option<String>,
    pub start_ms: i64,
    /// From connect to end; `None` when the call never connected.
    pub duration_secs: Option<i64>,
}

impl CallLog {
    /// `me` is my MRI (`8:orgid:<id>`).
    pub fn from_message(m: &Message, me: &str) -> Option<Self> {
        let raw: Raw = match m.properties.get("call-log")? {
            Value::String(s) => serde_json::from_str(s).ok()?,
            v => serde_json::from_value(v.clone()).ok()?,
        };
        let direction = match raw.call_direction.as_str() {
            "incoming" => Direction::Incoming,
            "outgoing" => Direction::Outgoing,
            _ => return None,
        };
        let outcome = match raw.call_state.as_str() {
            "accepted" => Outcome::Answered,
            "declined" => Outcome::Declined,
            _ => Outcome::Missed,
        };
        let listed = raw.participants.unwrap_or_default().into_iter().map(|id| RawParticipant { id, display_name: None });
        let mut others: Vec<Party> = Vec::new();
        for p in raw.originator_participant.into_iter().chain(raw.target_participant).chain(raw.participant_list.unwrap_or_default()).chain(listed) {
            // People (`8:`) and phone numbers (`4:`); not bots, call park or other services (`28:`).
            if p.id == me || !(p.id.starts_with("8:") || p.id.starts_with("4:")) {
                continue;
            }
            let name = p.display_name.filter(|n| !n.is_empty());
            match others.iter_mut().find(|o| o.mri == p.id) {
                Some(o) => o.name = o.name.take().or(name),
                None => others.push(Party { mri: p.id, name }),
            }
        }
        let thread_id = raw.thread_id.filter(|t| !t.is_empty());
        let kind = match thread_id.as_deref() {
            _ if others.iter().any(|o| o.mri.starts_with("4:")) => CallKind::Phone,
            Some(t) if t.contains("meeting_") => CallKind::Meeting,
            // A 1:1 chat's thread (`…@unq.gbl.spaces`) doesn't make it a group call.
            Some(t) if t.ends_with("@thread.v2") || t.ends_with("@thread.skype") => CallKind::Group,
            _ if others.len() > 1 => CallKind::Group,
            _ => CallKind::OneOnOne,
        };
        let start_ms = raw.start_time.as_deref().and_then(parse_ms).unwrap_or_else(|| m.arrival_ms());
        let duration_secs = match (raw.connect_time.as_deref().and_then(parse_ms), raw.end_time.as_deref().and_then(parse_ms)) {
            (Some(connect), Some(end)) if end >= connect => Some((end - connect) / 1000),
            _ => None,
        };
        Some(CallLog { id: m.id.clone(), call_id: raw.call_id, direction, kind, outcome, others, thread_id, start_ms, duration_secs })
    }

    /// Shown in red, and counted on the rail badge.
    pub fn is_missed(&self) -> bool {
        self.direction == Direction::Incoming && self.outcome != Outcome::Answered
    }
}

fn parse_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis())
}

/// Newest call log id read in Teams: the first field of the conversation's
/// `consumptionhorizon` (`{id};{ms};{clientMessageId}`).
pub fn horizon_id(properties: &Value) -> Option<i64> {
    properties.get("consumptionhorizon")?.as_str()?.split(';').next()?.parse().ok()
}

/// Missed calls newer than `horizon` (the rail badge).
pub fn unseen_missed(logs: &[CallLog], horizon: i64) -> usize {
    logs.iter().filter(|l| l.is_missed() && l.id.parse::<i64>().unwrap_or(0) > horizon).count()
}

/// "1h 4m", "14m 42s", "8s", like Teams' call history.
pub fn format_duration(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s}s"),
        _ => format!("{h}h {m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "8:orgid:00000000-0000-0000-0000-00000000000a";

    /// A `48:calllogs` message as chatsvc returns it (ids and names redacted).
    fn message(id: &str, log: Value) -> Message {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "conversationid": CALL_LOGS,
            "messagetype": "Text",
            "content": "Call Logs for Call 79462397-ccd9-4e56-9867-8814af6c9a7a",
            "from": format!("https://de.ng.msg.teams.microsoft.com/v1/users/ME/contacts/{ME}"),
            "imdisplayname": "",
            "properties": {"call-log": log.to_string(), "s2spartnername": "concore_gvc"}
        }))
        .unwrap()
    }

    fn participant(id: &str, name: Option<&str>) -> Value {
        serde_json::json!({"id": id, "tenantId": "t", "type": "default", "displayName": name, "applicationType": null, "alternateId": null})
    }

    const BOB: &str = "8:orgid:00000000-0000-0000-0000-00000000000b";
    const CAROL: &str = "8:orgid:00000000-0000-0000-0000-00000000000c";

    #[test]
    fn incoming_one_on_one_answered() {
        let m = message("1793633961886", serde_json::json!({
            "startTime": "2026-11-02T15:24:39.443338Z",
            "connectTime": "2026-11-02T15:24:43.0879468Z",
            "endTime": "2026-11-02T15:39:21.6616345Z",
            "callDirection": "incoming", "callType": "twoParty", "callState": "accepted",
            "originator": BOB, "target": ME,
            "originatorParticipant": participant(BOB, Some("Bob Example")),
            "targetParticipant": participant(ME, None),
            "callId": "79462397-ccd9-4e56-9867-8814af6c9a7a",
            "participants": null, "participantList": null, "threadId": null, "sessionType": "default"
        }));
        let log = CallLog::from_message(&m, ME).unwrap();
        assert_eq!(log.direction, Direction::Incoming);
        assert_eq!(log.kind, CallKind::OneOnOne);
        assert_eq!(log.outcome, Outcome::Answered);
        assert!(!log.is_missed());
        assert_eq!(log.others, vec![Party { mri: BOB.into(), name: Some("Bob Example".into()) }]);
        assert_eq!(log.start_ms, 1793633079443);
        assert_eq!(log.duration_secs, Some(878));
        assert_eq!(format_duration(878), "14m 38s");
    }

    /// New Teams logs most person-to-person calls as `multiParty` with a participant list;
    /// call park (`28:`) joins transferred calls.
    #[test]
    fn multi_party_with_one_other_person_is_one_on_one() {
        let m = message("1793030593874", serde_json::json!({
            "startTime": "2026-10-26T15:35:48.6820095Z",
            "connectTime": "2026-10-26T15:35:53.1271094Z",
            "endTime": "2026-10-26T16:03:13.797624Z",
            "callDirection": "outgoing", "callType": "multiParty", "callState": "accepted",
            "originator": ME, "target": BOB,
            "originatorParticipant": participant(ME, Some("Me")),
            "targetParticipant": participant(BOB, None),
            "callId": "e180452e",
            "participants": [ME, BOB, "28:00000000-0000-0000-0000-0000000000ff"],
            "participantList": [participant(ME, None), participant(BOB, None)],
            "threadId": null
        }));
        let log = CallLog::from_message(&m, ME).unwrap();
        assert_eq!((log.direction, log.kind), (Direction::Outgoing, CallKind::OneOnOne));
        assert_eq!(log.others, vec![Party { mri: BOB.into(), name: None }]);
        assert_eq!(log.duration_secs, Some(1640));
    }

    #[test]
    fn group_and_meeting_calls() {
        let group = |thread: Option<&str>, people: &[&str]| {
            let m = message("1793095472505", serde_json::json!({
                "startTime": "2026-10-27T09:41:02.1919238Z",
                "callDirection": "incoming", "callType": "multiParty", "callState": "accepted",
                "originator": BOB, "target": null,
                "originatorParticipant": participant(BOB, Some("Bob Example")),
                "targetParticipant": null,
                "callId": "786e4fb8",
                "participants": people,
                "threadId": thread, "messageId": "0"
            }));
            CallLog::from_message(&m, ME).unwrap()
        };
        let g = group(Some("19:2afc5792b6da4b798785b954b348bc2d@thread.v2"), &[ME, BOB]);
        assert_eq!(g.kind, CallKind::Group);
        assert_eq!(g.thread_id.as_deref(), Some("19:2afc5792b6da4b798785b954b348bc2d@thread.v2"));
        assert_eq!(g.duration_secs, None, "no connect/end time");
        assert_eq!(group(None, &[ME, BOB, CAROL]).kind, CallKind::Group);
        assert_eq!(group(Some("19:meeting_NzQ2@thread.v2"), &[ME, BOB]).kind, CallKind::Meeting);
        assert_eq!(group(Some("19:b_a@unq.gbl.spaces"), &[ME, BOB]).kind, CallKind::OneOnOne);
        assert_eq!(group(None, &[ME, BOB, "4:+4930123456"]).kind, CallKind::Phone);
    }

    #[test]
    fn missed_and_declined_count_as_missed_only_when_incoming() {
        let call = |id: &str, direction: &str, state: &str| {
            let m = message(id, serde_json::json!({
                "startTime": "2026-10-20T08:00:00Z", "endTime": "2026-10-20T08:00:20Z",
                "callDirection": direction, "callType": "twoParty", "callState": state,
                "originatorParticipant": participant(BOB, Some("Bob Example")),
                "targetParticipant": participant(ME, None), "callId": "c"
            }));
            CallLog::from_message(&m, ME).unwrap()
        };
        let logs = [call("10", "incoming", "missed"), call("20", "incoming", "declined"), call("30", "outgoing", "missed"), call("40", "incoming", "accepted")];
        assert_eq!(logs[0].outcome, Outcome::Missed);
        assert_eq!(logs[0].duration_secs, None);
        assert_eq!(logs[1].outcome, Outcome::Declined);
        assert_eq!(logs.iter().map(CallLog::is_missed).collect::<Vec<_>>(), [true, true, false, false]);
        assert_eq!(unseen_missed(&logs, 0), 2);
        assert_eq!(unseen_missed(&logs, 10), 1);
        assert_eq!(unseen_missed(&logs, 20), 0);
    }

    #[test]
    fn horizon_and_durations() {
        let p = serde_json::json!({"consumptionhorizon": "1793095472505;1793261203520;1793095472505", "isemptyconversation": "False"});
        assert_eq!(horizon_id(&p), Some(1793095472505));
        assert_eq!(horizon_id(&serde_json::json!({})), None);
        assert_eq!(format_duration(8), "8s");
        assert_eq!(format_duration(3840), "1h 4m");
        // Not a call log (or an unknown direction): skipped.
        let other: Message = serde_json::from_value(serde_json::json!({"id": "1", "properties": {}})).unwrap();
        assert!(CallLog::from_message(&other, ME).is_none());
    }
}
