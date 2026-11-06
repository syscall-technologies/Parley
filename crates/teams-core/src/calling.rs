//! Call signaling (NGC, M9): Meet now, joining its conversation, the echo test call,
//! mute and leave. Requests go to epconv and then to links the server returns; the server
//! answers by POSTing to our Trouter callback URLs (a second, calling-registered socket,
//! see [`TROUTER`]). Media (ICE, DTLS-SRTP) is `teams-media` (M10), which supplies the
//! offer's ICE credentials and fingerprint. Shapes and sequences: docs/calling.md §4–§7.

use std::net::{IpAddr, UdpSocket};

use serde_json::{Map, Value, json};

use crate::trouter::{self, uuid_v4};
use crate::{Error, Result, Session, auth};

/// `X-Microsoft-Skype-Client` (and `pstnContent.platformName`) of the captured web client.
pub const CLIENT: &str = "SkypeSpaces/1415/26101515216/os=macos; osVer=10.15.7; deviceType=computer; browser=chrome; browserVer=156.0.0.0/TsCallingVersion=2026.40.01.8/Ovb=1d7b6785828ef72ea1ae3da94082435119a87860";
/// Copied verbatim from the web client (the same in every capture).
const ENDPOINT_CAPABILITIES: u64 = 73463;
const CLIENT_ENDPOINT_CAPABILITIES: u64 = 114259690;
const LANGUAGE: &str = "en-us";
/// The screen sharing m-line (`applicationsharing-video`) of our offer.
pub const SHARE_MID: &str = "11";
/// Our camera's m-line (`main-video`, 100 SSRCs in the offer).
pub const CAMERA_MID: &str = "1";
/// The echo bot behind Settings → Devices → Make a test call.
pub const ECHO_BOT: &str = "28:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0";

/// The calling Trouter registration (startup netlog, 2026-11-04). The callbacks are
/// path-routed to whichever socket owns the `surl`; the registration is what lets
/// incoming-call pushes reach us.
pub const TROUTER: trouter::Client = trouter::Client {
    ua: "SkypeSpaces",
    app_id: "SkypeSpacesWeb",
    template_key: "SkypeSpacesWeb_2.6",
    reply: callback_reply,
};

/// Us as a call participant. `endpoint_id` is per app instance, `participant_id` per call.
#[derive(Debug, Clone)]
pub struct Me {
    pub mri: String,
    pub display_name: String,
    pub endpoint_id: String,
    pub participant_id: String,
}

impl Me {
    pub fn json(&self) -> Value {
        json!({"id": self.mri, "displayName": self.display_name, "endpointId": self.endpoint_id,
            "participantId": self.participant_id, "languageId": LANGUAGE})
    }
}

/// Our callback URLs for one call: `<surl>callAgent/<session>/<8 hex>/<kind>/`.
#[derive(Debug, Clone)]
pub struct Callbacks {
    surl: String,
    session_id: String,
}

impl Callbacks {
    pub fn new(surl: &str, session_id: &str) -> Self {
        let surl = if surl.ends_with('/') { surl.to_string() } else { format!("{surl}/") };
        Self { surl, session_id: session_id.to_string() }
    }

    /// A fresh link for `kind` (like `call/acceptance`); every link has its own 8-hex id.
    pub fn link(&self, kind: &str) -> String {
        let cause = &uuid_v4()[..8];
        format!("{}callAgent/{}/{cause}/{kind}/", self.surl, self.session_id)
    }

    /// `{name: link(<group>/<name>)}` for each name.
    fn links(&self, group: &str, names: &[&str]) -> Value {
        names.iter().map(|n| (n.to_string(), json!(self.link(&format!("{group}/{n}"))))).collect::<Map<_, _>>().into()
    }
}

/// `(session id, kind)` of a callback request path, e.g. `call/acceptance`.
pub fn parse_callback_path(path: &str) -> Option<(String, String)> {
    let rest = path.split("/callAgent/").nth(1)?;
    let mut parts = rest.trim_end_matches('/').splitn(3, '/');
    let session = parts.next()?;
    let _cause = parts.next()?;
    let kind = parts.next()?;
    Some((session.to_string(), kind.to_string()))
}

/// Trouter reply for the calling socket. `call/acceptance` is acknowledged in the reply
/// itself (no separate POST, capture d), echoing the chain and message ids.
pub fn callback_reply(surl: &str, req: &Value) -> Value {
    let mut reply = trouter::ack(req);
    let path = req.get("url").and_then(Value::as_str).unwrap_or("");
    if let Some((session, kind)) = parse_callback_path(path).filter(|(_, k)| k == "call/acceptance") {
        log::debug!("calling: acknowledging {kind}");
        for name in ["X-Microsoft-Skype-Chain-ID", "X-Microsoft-Skype-Message-ID"] {
            if let Some(v) = trouter::header(req, name) {
                reply["headers"][name] = json!(v);
            }
        }
        reply["body"] = json!(acceptance_ack(&Callbacks::new(surl, &session)).to_string());
    }
    reply
}

pub fn acceptance_ack(cb: &Callbacks) -> Value {
    let links = cb.links(
        "call",
        &["mediaRenegotiation", "transfer", "replacement", "balanceUpdate", "retargetCompletion", "controlVideoStreaming", "updateMediaDescriptions"],
    );
    json!({"callAcceptanceAcknowledgement": {"links": links}})
}

// ---- Meet now (middle tier) ----

#[derive(Debug, Clone, PartialEq)]
pub struct MeetNow {
    /// `19:meeting_…@thread.v2`, the meeting chat.
    pub thread_id: String,
    pub join_url: String,
    pub meeting_code: String,
    pub passcode: String,
}

pub fn meet_now_body(subject: &str) -> Value {
    json!({"meetingType": "MeetNow", "isStreamEnabled": false, "subject": subject, "unhideChatThread": true})
}

/// Reads `schedulingService/create`'s `value`; meeting code and passcode come from
/// `shortJoinUrl` (`…/meet/<code>?p=<passcode>`).
pub fn parse_meet_now(v: &Value) -> Result<MeetNow> {
    let v = v.get("value").unwrap_or(v);
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_string);
    let missing = |what: &str| Error::Other(format!("meet now: no {what}"));
    let short = s("/links/shortJoinUrl").ok_or_else(|| missing("shortJoinUrl"))?;
    let url = url::Url::parse(&short).map_err(|e| Error::Other(e.to_string()))?;
    let code = url.path_segments().and_then(|mut p| p.next_back()).filter(|c| !c.is_empty()).ok_or_else(|| missing("meeting code"))?;
    let passcode = url.query_pairs().find(|(k, _)| k == "p").map(|(_, v)| v.into_owned()).unwrap_or_default();
    Ok(MeetNow {
        thread_id: s("/groupContext/threadId").ok_or_else(|| missing("thread id"))?,
        join_url: s("/links/join").unwrap_or_default(),
        meeting_code: code.to_string(),
        passcode,
    })
}

// ---- The dev meeting (one Meet now kept for development, Boss's rule) ----

pub const DEV_MEETING_TOPIC: &str = "msteams-rework dev meeting";
/// Where M11 kept the dev meeting, per worktree (lost with the worktree). Still read as a fallback.
pub const DEV_MEETING_OLD_PATH: &str = "target/tmp/m11-meeting.json";

/// Where the dev meeting's join info is written: `PARLEY_DEV_MEETING`, else
/// `~/Library/Application Support/Parley/dev-meeting.json`, shared by every worktree.
pub fn dev_meeting_path() -> std::path::PathBuf {
    match std::env::var_os("PARLEY_DEV_MEETING") {
        Some(p) => p.into(),
        None => crate::data_dir().join("dev-meeting.json"),
    }
}

/// The dev meeting file to read: `dev_meeting_path()`, or the old per-worktree file when only that exists.
pub fn dev_meeting_file() -> std::path::PathBuf {
    let path = dev_meeting_path();
    if std::env::var_os("PARLEY_DEV_MEETING").is_none() && !path.exists() && std::path::Path::new(DEV_MEETING_OLD_PATH).exists() {
        return DEV_MEETING_OLD_PATH.into();
    }
    path
}

/// Meeting chats titled `topic` in a chatsvc conversation list, in list order (newest first).
pub fn find_meeting_threads(conversations: &Value, topic: &str) -> Vec<String> {
    let list = conversations.get("conversations").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter(|c| {
            let p = &c["threadProperties"];
            p["threadType"] == "meeting" && p["topic"] == topic
        })
        .filter_map(|c| c["id"].as_str().map(str::to_string))
        .collect()
}

/// The dev meeting file (`{threadId, joinUrl}`, as `probe call meetnow` writes it) from
/// `GET /v1/threads/<id>`: the join URL is in `properties.meeting`, a JSON string. A
/// Meet now's thread has no meeting code or passcode (`meetingData` is null), so the
/// join is sent without `meetingData`.
pub fn dev_meeting_from_thread(thread: &Value) -> Result<Value> {
    let thread_id = thread["id"].as_str().ok_or(Error::Other("thread: no id".into()))?;
    let meeting: Value = thread
        .pointer("/properties/meeting")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .ok_or(Error::Other(format!("thread {thread_id}: no meeting property")))?;
    let mut out = json!({"threadId": thread_id});
    if let Some(url) = meeting["meetingJoinUrl"].as_str() {
        out["joinUrl"] = url.into();
    }
    Ok(out)
}

/// A meeting to join. `organizer_id` and `tenant_id` are bare GUIDs.
#[derive(Debug, Clone, PartialEq)]
pub struct MeetingRef {
    pub thread_id: String,
    pub tenant_id: String,
    pub organizer_id: String,
    pub meeting_code: Option<String>,
    pub passcode: Option<String>,
}

/// A meeting from its join link, `https://teams.microsoft.com/l/meetup-join/<thread>/0?context={"Tid":…,"Oid":…}`,
/// percent-encoded (calendar, CSA `meetingJoinUrl`) or plain (pasted in messages). `tenant` is used
/// when the context has no `Tid`. `None` when it is not one or has no organizer (`Oid`).
/// shortcut: channel meetings (message id not `0`) are refused, `groupChat.messageId` is always `"0"`;
/// carry the message id in `MeetingRef` once one is tested.
pub fn meeting_from_join_url(link: &str, tenant: &str) -> Option<MeetingRef> {
    let url = url::Url::parse(link).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("teams.microsoft.com") {
        return None;
    }
    let decode = |s: &str| percent_encoding::percent_decode_str(s).decode_utf8().ok().map(|s| s.into_owned());
    let mut path = url.path_segments()?;
    if (path.next(), path.next()) != (Some("l"), Some("meetup-join")) {
        return None;
    }
    let thread = decode(path.next()?).filter(|t| t.starts_with("19:") && t.ends_with("@thread.v2"))?;
    if path.next() != Some("0") {
        return None;
    }
    let context = url.query_pairs().find(|(k, _)| k == "context")?.1;
    let context: Value = serde_json::from_str(&context).ok()?;
    let id = |k: &str| context.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    Some(MeetingRef {
        thread_id: thread,
        tenant_id: id("Tid").unwrap_or_else(|| tenant.to_string()),
        organizer_id: id("Oid")?,
        meeting_code: None,
        passcode: None,
    })
}

// ---- Request bodies ----

const CONVERSATION_LINKS: [&str; 6] =
    ["conversationEnd", "conversationUpdate", "localParticipantUpdate", "addParticipantSuccess", "addParticipantFailure", "receiveMessage"];
const CONVERSATION_LINKS_FULL: [&str; 9] = [
    "conversationEnd", "conversationUpdate", "localParticipantUpdate", "addParticipantSuccess", "addParticipantFailure",
    "addModalitySuccess", "addModalityFailure", "confirmUnmute", "receiveMessage",
];

fn conversation_request(cb: &Callbacks, full: bool) -> Value {
    let names: &[&str] = if full { &CONVERSATION_LINKS_FULL } else { &CONVERSATION_LINKS };
    let mut r = json!({
        "subject": null,
        "roster": {"type": "Delta", "rosterUpdate": cb.link("conversation/rosterUpdate")},
        "properties": {"allowConversationWithoutHost": true, "enableGroupCallEventMessages": true,
            "enableGroupCallUpgradeMessage": false, "enableGroupCallMeetupGeneration": false},
        "links": cb.links("conversation", names),
    });
    if full {
        r["conversationType"] = Value::Null;
        r["suppressDialout"] = json!(true);
    }
    r
}

fn endpoint_state(seq: u32, preheat: Option<u32>) -> Value {
    let mut props = json!({"additionalEndpointProperties": {"infoShownInReportMode": "FullInformation"}});
    if let Some(p) = preheat {
        props["preheatProperties"] = json!(p);
    }
    json!({"endpointStateSequenceNumber": seq, "endpointProperties": props})
}

/// The meeting's epconv POST: creates or finds the conversation of a meeting thread. No
/// offer yet; it goes in the [`call_body`] POSTed to the returned `conversationController`.
pub fn epconv_meeting_body(me: &Me, cb: &Callbacks, m: &MeetingRef) -> Value {
    json!({
        "conversationRequest": conversation_request(cb, false),
        "groupContext": null,
        "groupChat": {"threadId": m.thread_id, "messageId": "0"},
        "participants": {"from": me.json()},
        "capabilities": null,
        "endpointCapabilities": ENDPOINT_CAPABILITIES,
        "clientEndpointCapabilities": CLIENT_ENDPOINT_CAPABILITIES,
        "endpointMetadata": {"holographicCapabilities": 3},
        "meetingInfo": {"tenantId": m.tenant_id, "organizerId": m.organizer_id},
        "endpointState": endpoint_state(0, None),
    })
}

pub enum Target<'a> {
    /// Join a meeting's conversation (POSTed to its `conversationController`).
    Meeting(&'a MeetingRef),
    /// The echo test call (POSTed to epconv; the bot is added afterwards).
    TestCall,
}

/// Join a meeting, or start the test call: the full body with `callInvitation` and our SDP offer.
pub fn call_body(me: &Me, cb: &Callbacks, target: &Target, offer_sdp: &str, media_leg_id: &str) -> Value {
    let mut body = json!({
        "conversationRequest": conversation_request(cb, true),
        "contentSharing": null,
        "participants": {"from": me.json(), "to": []},
        "capabilities": null,
        "endpointCapabilities": ENDPOINT_CAPABILITIES,
        "clientEndpointCapabilities": CLIENT_ENDPOINT_CAPABILITIES,
        "endpointMetadata": {"holographicCapabilities": 3},
        "groupContext": null,
        "callInvitation": {
            "callModalities": ["Audio", "ScreenViewer"],
            "replaces": null, "transferor": null, "clientTransferContext": null, "customContext": null,
            "links": cb.links("call", &["progress", "mediaAnswer", "acceptance", "redirection", "end"]),
            "clientContentForMediaController": cb.links("call", &["controlVideoStreaming", "csrcInfo"]),
            "pstnContent": {"emergencyCallCountry": "", "platformName": CLIENT, "publicApiCall": false},
            "emergencyContent": null,
            "mediaContent": {
                "blob": offer_sdp,
                "contentType": "application/sdp-ngc-1.0",
                // The SDP says sendrecv; this is the real intent per mid (camera and sharing off).
                "mediaDescriptions": {
                    "descriptions": (["1", "2", "3", "4", "5", "6", "11"].map(|mid| json!({"mid": mid, "direction": "recvonly"}))),
                    "requestId": 1,
                },
                "applyChannelParameters": {"multiChannelParameter": {"mids": ["*"],
                    "mediaParameter": r#"{"sendSideBWSeed":{"seedValueBitsPerSec":600000}}"#}},
                "mediaLegId": media_leg_id,
            },
            "voicemailSettings": {},
            "locationContent": null, "networkContent": null, "areaContent": null,
        },
        "participantPropertyBag": {"aiVoiceConsent": {"value": {"aiVoiceConsentValue": "1"}, "sequenceNumber": 0}},
    });
    match target {
        Target::Meeting(m) => {
            body["groupChat"] = json!({"threadId": m.thread_id, "messageId": "0"});
            body["meetingInfo"] = json!({"organizerId": m.organizer_id, "tenantId": m.tenant_id});
            if let (Some(code), Some(pass)) = (&m.meeting_code, &m.passcode) {
                body["meetingData"] = json!({"meetingCode": code, "passcode": pass});
            }
            body["endpointState"] = endpoint_state(0, Some(1));
        }
        Target::TestCall => {
            body["conversationRequest"]["scenario"] = json!("UserInitiatedTestCall");
            body["groupChat"] = Value::Null;
            body["meetingInfo"] = Value::Null;
            body["meetingData"] = Value::Null;
            body["endpointState"] = endpoint_state(1, None);
        }
    }
    body
}

/// Adds the echo bot to the test call (`links.addParticipantAndModality`). Its chat is the
/// 1:1 `19:<my oid>_<bot app id>@unq.gbl.spaces` thread.
pub fn add_bot_body(me: &Me, cb: &Callbacks, bot_mri: &str) -> Value {
    let oid = me.mri.rsplit(':').next().unwrap_or("");
    let bot = bot_mri.rsplit(':').next().unwrap_or("");
    json!({
        "disableUnmute": false,
        "participants": {"from": me.json(), "to": [{"id": bot_mri, "participantId": uuid_v4()}]},
        "participantInvitationData": {},
        "replacementDetails": null,
        "groupContext": null,
        "groupChat": {"threadId": format!("19:{oid}_{bot}@unq.gbl.spaces"), "messageId": null},
        "links": cb.links("conversation", &["addParticipantSuccess", "addParticipantFailure"]),
    })
}

/// `links.updateEndpointState`: `muted` `None` is the post-join state (preheat off).
pub fn endpoint_state_body(me: &Me, seq: u32, muted: Option<bool>) -> Value {
    let mut state = json!({"endpointStateSequenceNumber": seq, "endpointProperties": {"preheatProperties": 0}});
    if let Some(m) = muted {
        state["state"] = json!({"isMuted": m});
    }
    json!({"from": me.json(), "endpointState": state})
}

pub fn leave_body(me: &Me) -> Value {
    json!({
        "participants": {"from": me.json()},
        "conversationTransactionEnd": {"reason": "noError", "code": 0, "phrase": "ConversationEndNoModalityConnected"},
        "callTransactionEnd": {"code": 0, "subCode": 0, "phrase": "CallEndReasonLocalUserInitiated", "resultCategories": ["Success"]},
    })
}

/// `links.admit` (organiser, §20): let these lobby participants (`(mri, displayName)`) in.
/// The server answers on `admitParticipantSuccess` / `admitParticipantFailure`.
pub fn admit_body(me: &Me, cb: &Callbacks, to: &[(String, String)]) -> Value {
    let to: Vec<Value> = to.iter().map(|(id, name)| json!({"id": id, "displayName": name})).collect();
    json!({
        "participants": {"from": me.json(), "to": to},
        "links": {
            "admitFailure": cb.link("conversation/admitParticipantFailure"),
            "admitSuccess": cb.link("conversation/admitParticipantSuccess"),
        },
        "debugContent": {"causeId": uuid_v4()},
    })
}

/// `links.admitAll` (organiser, §20): everyone in the lobby. The server answers on
/// `admitAllStatus` with this `operationId`.
pub fn admit_all_body(me: &Me, cb: &Callbacks, operation_id: &str) -> Value {
    json!({
        "participants": {"from": me.json()},
        "links": {"admitAllStatus": cb.link("conversation/admitAllStatus")},
        "operationId": operation_id,
        "debugContent": {"causeId": operation_id},
    })
}

/// Screenshare, step 1 (`links.updateParticipantProperties`, capture c): we become the screen
/// sharer. `sequenceNumber` was 1 for every share in the capture.
pub fn screen_sharer_body(me: &Me, cb: &Callbacks) -> Value {
    json!({
        "from": {"id": me.mri, "endpointId": me.endpoint_id, "participantId": me.participant_id},
        "to": [{"id": me.mri, "propertyBag": {"screenSharerAttributes": {"sequenceNumber": 1, "value": {"source": 1}}}}],
        "links": {"updateParticipantPropertiesStatus": cb.link("conversation/updateParticipantPropertiesStatus")},
        "operationId": uuid_v4(),
    })
}

/// Camera on, step 1 (`callAcceptance.links.applyChannelParameters`, cc `mcProxy`, capture a):
/// what our camera can send on mid 1. The web client says 1280×1280 (the larger side, so
/// portrait fits too), 30 fps, 3 simulcast streams; we send one 720p30 layer. `seq` is the
/// call's one `applyChannelParameters` counter ([`crate::video::next_sequence`]).
pub fn camera_caps_body(seq: u32) -> Value {
    let caps = json!({"maxVideoSendCapabilities": {"caps": {
        "max-width": 1280, "max-height": 1280, "max-fps": 30, "max-streams": 1, "max-layers": 1, "sequence-number": seq,
    }}});
    json!({"applyChannelParameters": {"multiChannelParameter": {"mids": [CAMERA_MID], "mediaParameter": caps.to_string()}}})
}

/// Camera and screenshare toggles (`callAcceptance.links.updateMediaDescriptions`,
/// reinviteless): the intent per video mid. Mids 2–6 always receive only; the camera flips
/// mid 1 to `sendrecv` + `main-video`, sharing flips mid 11 to `sendonly`. `tag` is
/// `<participantId>;v_<N>` for a camera change, `;ss_<N>` for a share (N counts camera-ons and
/// shares, the matching off reuses it).
pub fn media_descriptions_body(camera: bool, sharing: bool, tag: &str, request_id: u32) -> Value {
    let mut descriptions = vec![if camera {
        json!({"mid": CAMERA_MID, "direction": "sendrecv", "label": "main-video"})
    } else {
        json!({"mid": CAMERA_MID, "direction": "recvonly"})
    }];
    descriptions.extend(["2", "3", "4", "5", "6"].iter().map(|mid| json!({"mid": mid, "direction": "recvonly"})));
    descriptions.push(if sharing {
        json!({"mid": SHARE_MID, "direction": "sendonly", "label": "applicationsharing-video"})
    } else {
        json!({"mid": SHARE_MID, "direction": "recvonly"})
    });
    json!({"UpdateMediaDescriptions": {"mediaDescriptions": {"descriptions": descriptions, "negotiationTag": tag, "requestId": request_id}}})
}

/// Raise hand (`links.publishState`, capture a): answered by `publishStateResponse{typeRank,
/// stateId}`; the state id is what lowering removes. `seq` is the call's one state counter
/// (shared with [`remove_state_body`]: 1 to raise, 2 to lower in the capture).
pub fn raise_hand_body(me: &Me, seq: u32) -> Value {
    json!({"from": me.json(), "publishedState": {"content": {"skinTone": 0}, "level": "user", "stateType": "raiseHands", "sequenceNumber": seq}})
}

/// Lower hand (`links.removeState`): removes the published states `state_ids`.
pub fn remove_state_body(me: &Me, seq: u32, state_ids: &[&str]) -> Value {
    json!({"from": me.json(), "sequenceNumber": seq, "scope": "specified", "stateIds": state_ids})
}

/// The meeting reactions of Teams' React menu, by wire name (`sendMessage` `Reaction`).
pub const REACTIONS: [&str; 5] = ["like", "heart", "applause", "laugh", "surprised"];

/// A reaction to everyone (`links.sendMessage`, capture a; 202). Everyone, us included,
/// gets it back as `conversation/receiveMessage`.
pub fn reaction_body(me: &Me, name: &str) -> Value {
    json!({"from": me.json(), "messageContent": [{
        "operationId": uuid_v4(),
        "payload": {"values": [{"id": uuid_v4(), "name": name, "count": 1, "attributes": {"skinTone": 0}}]},
        "scope": "all", "to": [], "type": "Reaction",
    }]})
}

/// `links.callLeg` keepalive, every 0.9 × `callKeepAliveInterval`.
pub fn keepalive_body() -> Value {
    json!({"callParticipantUpdate": {}})
}

// ---- Responses and callbacks ----

/// A conversation response (epconv 201, join 200) or `conversationUpdate` push.
#[derive(Debug, Clone, Default)]
pub struct Conversation {
    pub controller: String,
    /// `leave`, `updateEndpointState`, `addParticipantAndModality`, `subscribe`, ...
    pub links: Map<String, Value>,
    /// `scheduledMeeting`, `adHocMeeting`, ...
    pub conversation_type: String,
}

impl Conversation {
    pub fn link(&self, name: &str) -> Option<&str> {
        self.links.get(name)?.as_str()
    }
}

pub fn parse_conversation(v: &Value) -> Option<Conversation> {
    Some(Conversation {
        controller: v.get("conversationController")?.as_str()?.to_string(),
        links: v.get("links").and_then(Value::as_object).cloned().unwrap_or_default(),
        conversation_type: v.pointer("/state/conversationType").and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

/// `call/acceptance`: the MP's SDP answer and the call-leg links.
#[derive(Debug, Clone, Default)]
pub struct Acceptance {
    pub links: Map<String, Value>,
    pub answer_sdp: String,
    pub keepalive_secs: u64,
    /// `debugContent.MPInstanceServiceUri`, the media processor serving us.
    pub media_processor: String,
    /// `controllerName` is `lobby`: we joined but wait in the meeting's lobby (§20).
    pub lobby: bool,
}

pub fn parse_acceptance(v: &Value) -> Option<Acceptance> {
    let a = v.get("callAcceptance")?;
    Some(Acceptance {
        links: a.get("links").and_then(Value::as_object).cloned().unwrap_or_default(),
        answer_sdp: a.pointer("/mediaContent/blob").and_then(Value::as_str).unwrap_or("").to_string(),
        keepalive_secs: a.get("callKeepAliveInterval").and_then(Value::as_u64).unwrap_or(0),
        media_processor: v.pointer("/debugContent/MPInstanceServiceUri").and_then(Value::as_str).unwrap_or("").to_string(),
        lobby: a.get("controllerName").and_then(Value::as_str) == Some("lobby"),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Participant {
    pub mri: String,
    pub name: String,
    pub state: String,
    pub endpoints: Vec<Endpoint>,
    /// Their raised hand (`publishedStates` `raiseHands`, per user, not per endpoint).
    pub hand: Option<Hand>,
}

/// A raised hand: `typeRank` grows with the time of raising (hands are listed by it), and
/// `stateId` is what `removeState` takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Hand {
    pub rank: u64,
    pub state_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub id: String,
    pub participant_id: String,
    /// Has a `call` (in the meeting); otherwise in the lobby or gone.
    pub in_call: bool,
    pub in_lobby: bool,
    /// `endpointState.state.isMuted`, present after the first mute toggle.
    pub muted: Option<bool>,
    /// A `call.mediaStreams` entry of type `applicationsharing-video` that sends: this
    /// endpoint is sharing its screen.
    pub sharing: bool,
    /// The `sourceId` of the endpoint's camera (`video`) and share streams while they send:
    /// what a source request asks the MP for (docs/calling.md §16).
    pub video: Option<u32>,
    pub share: Option<u32>,
    /// The share stream's `mdRequestId`: the `updateMediaDescriptions` request the roster
    /// reflects, whatever its direction (takeover detection, [`Call::share_taken_over`]).
    pub share_request: Option<u64>,
    /// The audio stream's `sourceId`: the CSRC the MP's audio carries while it talks.
    pub audio: Option<u32>,
}

impl Participant {
    /// A participant whose endpoints have neither `call` nor `lobby` has left.
    pub fn present(&self) -> bool {
        self.endpoints.iter().any(|e| e.in_call || e.in_lobby)
    }
}

/// The participants of a `rosterUpdate` (a delta) or of a join response's `roster`.
pub fn parse_roster(v: &Value) -> Vec<Participant> {
    let Some(map) = v.get("participants").and_then(Value::as_object) else { return vec![] };
    map.iter()
        .map(|(mri, p)| Participant {
            mri: mri.clone(),
            name: p.pointer("/details/displayName").and_then(Value::as_str).unwrap_or("").to_string(),
            state: p.get("state").and_then(Value::as_str).unwrap_or("").to_string(),
            endpoints: p
                .get("endpoints")
                .and_then(Value::as_object)
                .map(|eps| {
                    eps.iter()
                        .map(|(id, e)| Endpoint {
                            id: id.clone(),
                            participant_id: e.get("participantId").and_then(Value::as_str).unwrap_or("").to_string(),
                            in_call: e.get("call").is_some(),
                            in_lobby: e.get("lobby").is_some(),
                            muted: e.pointer("/endpointState/state/isMuted").and_then(Value::as_bool),
                            sharing: sending_source(e, "applicationsharing-video").is_some(),
                            video: sending_source(e, "video"),
                            share: sending_source(e, "applicationsharing-video"),
                            share_request: e.pointer("/call/mediaStreams").and_then(Value::as_array).and_then(|ms| {
                                ms.iter().find(|s| s.get("type").and_then(Value::as_str) == Some("applicationsharing-video"))?.get("mdRequestId")?.as_u64()
                            }),
                            audio: sending_source(e, "audio"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            hand: p.get("publishedStates").and_then(Value::as_array).and_then(|states| {
                let s = states.iter().find(|s| s.get("stateType").and_then(Value::as_str) == Some("raiseHands"))?;
                Some(Hand { rank: s.get("typeRank").and_then(Value::as_u64).unwrap_or(0), state_id: s.get("stateId")?.as_str()?.to_string() })
            }),
        })
        .collect()
}

/// `publishStateResponse.stateId` of a raise hand.
pub fn parse_publish_state(v: &Value) -> Option<String> {
    Some(v.pointer("/publishStateResponse/stateId")?.as_str()?.to_string())
}

/// A meeting reaction: who sent it (MRI and endpoint) and its wire name.
#[derive(Debug, Clone, PartialEq)]
pub struct Reaction {
    pub mri: String,
    pub endpoint_id: String,
    pub name: String,
}

/// `conversation/receiveMessage` of type `Reaction` (capture d): one per `payload.values` entry.
pub fn parse_reactions(v: &Value) -> Vec<Reaction> {
    if v.get("type").and_then(Value::as_str) != Some("Reaction") {
        return vec![];
    }
    let from = |k: &str| v.pointer(&format!("/from/{k}")).and_then(Value::as_str).unwrap_or("").to_string();
    let values = v.pointer("/payload/values").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    values
        .iter()
        .filter_map(|r| Some(Reaction { mri: from("id"), endpoint_id: from("endpointId"), name: r.get("name")?.as_str()?.to_string() }))
        .collect()
}

/// The `sourceId` of an endpoint's `call.mediaStreams` entry of `kind` whose direction sends
/// (`sendrecv` or `sendonly`, as the web client checks).
fn sending_source(endpoint: &Value, kind: &str) -> Option<u32> {
    endpoint.pointer("/call/mediaStreams")?.as_array()?.iter().find_map(|s| {
        let sends = s.get("direction").and_then(Value::as_str).is_some_and(|d| d == "sendrecv" || d == "sendonly");
        (s.get("type").and_then(Value::as_str) == Some(kind) && sends).then(|| s.get("sourceId")?.as_u64().map(|v| v as u32)).flatten()
    })
}

/// `call/controlVideoStreaming` (the MP asks a sender for video): each `controlInfo` entry's
/// `sourceId` and its `fmtParams` strings (`max-fs=…;max-fps=…;ssrc=…;KeyFrame=1`, one per
/// layer). The web client reads the same from MCP when its data channel is up; we have none,
/// so this callback is the only way. Parsed by `teams_media::camera`.
pub fn control_video_streaming(v: &Value) -> Vec<(u64, Vec<String>)> {
    let infos = v.pointer("/controlVideoStreaming/controlInfo");
    let infos: Vec<&Value> = match infos {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(o @ Value::Object(_)) => vec![o],
        _ => return vec![],
    };
    infos
        .into_iter()
        .map(|i| {
            let source = i.get("sourceId").and_then(|s| s.as_u64().or_else(|| s.as_str()?.parse().ok())).unwrap_or(0);
            let params = match (i.get("fmtParamsList").and_then(Value::as_array), i.get("fmtParams").and_then(Value::as_str)) {
                (Some(list), _) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                (None, Some(one)) => vec![one.to_string()],
                (None, None) => vec![],
            };
            (source, params)
        })
        .collect()
}

/// Who waits in the lobby: participants with a `lobby` endpoint and none in the call.
pub fn lobby(roster: &[Participant]) -> Vec<&Participant> {
    roster.iter().filter(|p| p.endpoints.iter().any(|e| e.in_lobby) && !p.endpoints.iter().any(|e| e.in_call)).collect()
}

/// The share for the stage: the first other endpoint in the call that shares, as
/// (participant, share `sourceId`). None while we present ourselves: Teams has one
/// presenter, and the one we took over may still look like it shares until its client stops
/// (§25), its last frame frozen.
pub fn presenter<'a>(roster: &'a [Participant], endpoint_id: &str, we_share: bool) -> Option<(&'a Participant, u32)> {
    if we_share {
        return None;
    }
    roster.iter().find_map(|p| Some((p, p.endpoints.iter().find_map(|e| e.share.filter(|_| e.in_call && e.id != endpoint_id))?)))
}

/// Our own endpoint in the roster: `Some(true)` while it waits in the lobby, `Some(false)` once
/// it is in the call (admitted), `None` while the roster doesn't have it.
pub fn self_in_lobby(roster: &[Participant], mri: &str, endpoint_id: &str) -> Option<bool> {
    let e = roster.iter().filter(|p| p.mri == mri).flat_map(|p| &p.endpoints).find(|e| e.id == endpoint_id)?;
    Some(e.in_lobby && !e.in_call)
}

/// What to tell the user when a call ends on the server's side: Teams' wording for the lobby
/// sub-codes (`DeniedInLobby` 5854, `TimedOutInLobby` 5855, `MaxLobbyParticipantLimitReached`
/// 5807), the raw code otherwise.
pub fn end_reason(code: i64, sub_code: i64, phrase: &str) -> String {
    match sub_code {
        5854 => "Sorry, but you were denied access to the meeting.".into(),
        5855 => "Sorry, no one has responded to your request to join. Please try again.".into(),
        5807 => "The meeting lobby is full right now. Please try again in a few minutes.".into(),
        _ => format!("the call ended ({code} {phrase})"),
    }
}

/// The outcome of an admit callback: `admitParticipantSuccess` `{participants:[mri…]}`,
/// `admitParticipantFailure` `{participants:{mri:{code, subCode, phrase}}}`, `admitAllStatus`
/// `{transactionResponse:{operationId, result:{code, subCode}}}` (0 or 2xx is success).
fn admit_result(kind: &str, body: &Value) -> std::result::Result<(), String> {
    match kind {
        "conversation/admitParticipantFailure" => {
            let why = body.get("participants").and_then(Value::as_object).and_then(|m| m.values().next()).map(|f| {
                let code = f.get("code").and_then(Value::as_i64).unwrap_or(0);
                format!("{code} {}", f.get("phrase").and_then(Value::as_str).unwrap_or(""))
            });
            Err(why.unwrap_or_default().trim().to_string())
        }
        "conversation/admitAllStatus" => {
            let result = body.pointer("/transactionResponse/result");
            let code = result.and_then(|r| r.get("code")).and_then(Value::as_i64).unwrap_or(0);
            if code == 0 || (200..300).contains(&code) {
                Ok(())
            } else {
                Err(format!("{code} {}", result.and_then(|r| r.get("phrase")).and_then(Value::as_str).unwrap_or("")).trim().to_string())
            }
        }
        _ => Ok(()),
    }
}

/// Applies a `rosterUpdate` delta: changed participants replace their entry (by MRI) or
/// are added, and those who left are removed.
pub fn merge_roster(roster: &mut Vec<Participant>, delta: Vec<Participant>) {
    for p in delta {
        roster.retain(|q| q.mri != p.mri);
        if p.present() {
            roster.push(p);
        }
    }
}

/// A root-path push `{"evt": 115, "cp": <base64 gzip JSON>}` (115 active call started,
/// 116 no active calls, 107 incoming 1:1 call...). `gp` is plain base64.
pub fn parse_root_event(v: &Value) -> Option<(u64, Value)> {
    use base64::Engine;
    let evt = v.get("evt")?.as_u64()?;
    let payload = if let Some(cp) = v.get("cp").and_then(Value::as_str) {
        trouter::inflate_base64(cp).and_then(|s| serde_json::from_str(&s).ok())
    } else if let Some(gp) = v.get("gp").and_then(Value::as_str) {
        base64::engine::general_purpose::STANDARD.decode(gp).ok().and_then(|b| serde_json::from_slice(&b).ok())
    } else {
        None
    };
    Some((evt, payload.unwrap_or(Value::Null)))
}

#[derive(Debug, Clone)]
pub enum CallEvent {
    Accepted(Acceptance),
    Roster(Vec<Participant>),
    ConversationUpdate(Conversation),
    /// `conversation/receiveMessage` reactions (ours come back too).
    Reactions(Vec<Reaction>),
    /// `call/end` or `conversation/conversationEnd`.
    Ended { code: i64, sub_code: i64, phrase: String },
    /// An admit or admit-all callback: `Err` with the server's reason when it failed.
    Admitted(std::result::Result<(), String>),
    /// Any other callback, by kind (`conversation/updateParticipantPropertiesStatus`, ...).
    Other(String),
}

/// One call: our identity, callbacks, and the links the server has handed us so far.
pub struct Call {
    pub me: Me,
    pub cb: Callbacks,
    /// `X-Microsoft-Skype-Chain-ID`: one per call, on every request and callback.
    pub chain_id: String,
    pub session_id: String,
    pub conversation: Option<Conversation>,
    pub acceptance: Option<Acceptance>,
    state_seq: u32,
    /// `updateMediaDescriptions` request ids (the join's offer used 1).
    md_request: u32,
    /// Shares so far, for the `ss_<N>` negotiation tag.
    shares: u32,
    /// Camera-ons so far (the `v_<N>` tag).
    cameras: u32,
    /// What mids 1 and 11 currently send, for every `updateMediaDescriptions`.
    camera_on: bool,
    sharing: bool,
    /// `publishState` / `removeState` sequence numbers (one counter, as in the capture).
    publish_seq: u32,
}

impl Call {
    pub fn new(me: Me, surl: &str) -> Self {
        let session_id = uuid_v4();
        Self { cb: Callbacks::new(surl, &session_id), me, chain_id: uuid_v4(), session_id, conversation: None, acceptance: None, state_seq: 0, md_request: 1, shares: 0, cameras: 0, camera_on: false, sharing: false, publish_seq: 0 }
    }

    /// Applies a Trouter request to this call; `None` if it belongs to another call.
    pub fn on_callback(&mut self, path: &str, body: &Value) -> Option<CallEvent> {
        let (session, kind) = parse_callback_path(path)?;
        if session != self.session_id {
            return None;
        }
        Some(match kind.as_str() {
            "call/acceptance" => match parse_acceptance(body) {
                Some(a) => {
                    self.acceptance = Some(a.clone());
                    CallEvent::Accepted(a)
                }
                None => CallEvent::Other(kind),
            },
            "conversation/rosterUpdate" => CallEvent::Roster(parse_roster(body)),
            "conversation/receiveMessage" => CallEvent::Reactions(parse_reactions(body)),
            "conversation/conversationUpdate" => match parse_conversation(body) {
                Some(c) => {
                    // Updates carry the full, current link set.
                    if !c.links.is_empty() {
                        self.conversation = Some(c.clone());
                    }
                    CallEvent::ConversationUpdate(c)
                }
                None => CallEvent::Other(kind),
            },
            "call/end" | "conversation/conversationEnd" => {
                let end = body.get("callEnd").or_else(|| body.get("conversationEnd")).unwrap_or(body);
                CallEvent::Ended {
                    code: end.get("code").and_then(Value::as_i64).unwrap_or(0),
                    sub_code: end.get("subCode").and_then(Value::as_i64).unwrap_or(0),
                    phrase: end.get("phrase").and_then(Value::as_str).unwrap_or("").to_string(),
                }
            }
            "conversation/admitParticipantSuccess" | "conversation/admitParticipantFailure" | "conversation/admitAllStatus" => CallEvent::Admitted(admit_result(&kind, body)),
            _ => CallEvent::Other(kind),
        })
    }

    fn link(&self, name: &str) -> Result<String> {
        self.conversation
            .as_ref()
            .and_then(|c| c.link(name))
            .map(str::to_string)
            .ok_or_else(|| Error::Other(format!("call: no {name} link")))
    }

    /// Meeting, step 1: epconv finds (or creates) the meeting's conversation.
    pub async fn open_meeting(&mut self, session: &Session, m: &MeetingRef) -> Result<()> {
        self.conversation = Some(epconv(session, &self.chain_id, &epconv_meeting_body(&self.me, &self.cb, m)).await?);
        Ok(())
    }

    /// Meeting, step 2: join its `conversationController` with our offer. Returns the
    /// participants already in the roster.
    pub async fn join_meeting(&mut self, session: &Session, m: &MeetingRef, offer_sdp: &str) -> Result<Vec<Participant>> {
        let controller = self.conversation.as_ref().map(|c| c.controller.clone()).ok_or(Error::Other("call: not opened".into()))?;
        let body = call_body(&self.me, &self.cb, &Target::Meeting(m), offer_sdp, &media_leg_id());
        let joined = post(session, &self.chain_id, &controller, &body).await?;
        if let Some(c) = parse_conversation(&joined) {
            self.conversation = Some(c);
        }
        Ok(joined.get("roster").map(parse_roster).unwrap_or_default())
    }

    /// Test call, step 1: epconv with our offer (an ad-hoc conversation with only us).
    pub async fn start_test_call(&mut self, session: &Session, offer_sdp: &str) -> Result<()> {
        let body = call_body(&self.me, &self.cb, &Target::TestCall, offer_sdp, &media_leg_id());
        self.conversation = Some(epconv(session, &self.chain_id, &body).await?);
        Ok(())
    }

    /// Test call, step 2: add the echo bot (202; it joins via callbacks).
    pub async fn add_echo_bot(&self, session: &Session) -> Result<()> {
        let add = self.link("addParticipantAndModality")?;
        post(session, &self.chain_id, &add, &add_bot_body(&self.me, &self.cb, ECHO_BOT)).await?;
        Ok(())
    }

    /// Self mute (`Some`) or the post-join endpoint state (`None`).
    pub async fn update_endpoint_state(&mut self, session: &Session, muted: Option<bool>) -> Result<()> {
        self.state_seq += 1;
        let url = self.link("updateEndpointState")?;
        post(session, &self.chain_id, &url, &endpoint_state_body(&self.me, self.state_seq, muted)).await?;
        Ok(())
    }

    /// Starts sharing (reinviteless, §5f): we become the screen sharer, then mid 11 goes
    /// `sendonly`. The media must already be sending on mid 11.
    pub async fn start_sharing(&mut self, session: &Session) -> Result<()> {
        let url = self.link("updateParticipantProperties")?;
        post(session, &self.chain_id, &url, &screen_sharer_body(&self.me, &self.cb)).await?;
        self.shares += 1;
        self.sharing = true;
        self.update_media_descriptions(session, "ss", self.shares).await
    }

    /// Stops sharing: mid 11 back to `recvonly`, same negotiation tag.
    pub async fn stop_sharing(&mut self, session: &Session) -> Result<()> {
        self.sharing = false;
        self.update_media_descriptions(session, "ss", self.shares.max(1)).await
    }

    /// Someone else took the presenter role (docs/calling.md §25): while we share, the roster
    /// echoes our last `updateMediaDescriptions` on our own share stream without it sending.
    /// The request id tells this from a roster that predates our share (the web client's
    /// `checkOwnSharingStreamTakenOverViaRoster`); every request while sharing sends mid 11.
    pub fn share_taken_over(&self, roster: &[Participant]) -> bool {
        self.sharing
            && roster.iter().flat_map(|p| &p.endpoints).any(|e| e.id == self.me.endpoint_id && e.share.is_none() && e.share_request == Some(self.md_request as u64))
    }

    /// Camera on (capture a, §5f): our send capabilities for mid 1, then mid 1 `sendrecv`
    /// labelled `main-video`. The media must already be sending on mid 1.
    pub async fn start_camera(&mut self, session: &Session) -> Result<()> {
        let url = self.acceptance_link("applyChannelParameters")?;
        post(session, &self.chain_id, &url, &camera_caps_body(crate::video::next_sequence())).await?;
        self.cameras += 1;
        self.camera_on = true;
        self.update_media_descriptions(session, "v", self.cameras).await
    }

    /// Camera off: mid 1 back to `recvonly` without a label, same negotiation tag.
    pub async fn stop_camera(&mut self, session: &Session) -> Result<()> {
        self.camera_on = false;
        self.update_media_descriptions(session, "v", self.cameras.max(1)).await
    }

    fn acceptance_link(&self, name: &str) -> Result<String> {
        self.acceptance
            .as_ref()
            .and_then(|a| a.links.get(name)?.as_str())
            .map(str::to_string)
            .ok_or_else(|| Error::Other(format!("call: no {name} link")))
    }

    async fn update_media_descriptions(&mut self, session: &Session, kind: &str, n: u32) -> Result<()> {
        let url = self.acceptance_link("updateMediaDescriptions")?;
        self.md_request += 1;
        let tag = format!("{};{kind}_{n}", self.me.participant_id);
        let body = media_descriptions_body(self.camera_on, self.sharing, &tag, self.md_request);
        let resp = post(session, &self.chain_id, &url, &body).await?;
        match resp.get("code").and_then(Value::as_i64) {
            Some(0) | None => Ok(()),
            Some(code) => Err(Error::Other(format!("updateMediaDescriptions: {code} {}", resp.get("phrase").and_then(Value::as_str).unwrap_or("")))),
        }
    }

    /// Raise hand; returns its state id (for [`Call::lower_hand`]).
    pub async fn raise_hand(&mut self, session: &Session) -> Result<String> {
        let url = self.link("publishState")?;
        self.publish_seq += 1;
        let resp = post(session, &self.chain_id, &url, &raise_hand_body(&self.me, self.publish_seq)).await?;
        parse_publish_state(&resp).ok_or_else(|| Error::Other(format!("publishState: no stateId in {resp:.200}")))
    }

    /// Lower hand: removes the raised hand's state.
    pub async fn lower_hand(&mut self, session: &Session, state_id: &str) -> Result<()> {
        let url = self.link("removeState")?;
        self.publish_seq += 1;
        post(session, &self.chain_id, &url, &remove_state_body(&self.me, self.publish_seq, &[state_id])).await?;
        Ok(())
    }

    /// A reaction (one of [`REACTIONS`]) to everyone in the call.
    pub async fn react(&self, session: &Session, name: &str) -> Result<()> {
        let url = self.link("sendMessage")?;
        post(session, &self.chain_id, &url, &reaction_body(&self.me, name)).await?;
        Ok(())
    }

    /// Organiser: let these lobby participants (`(mri, displayName)`) in.
    pub async fn admit(&self, session: &Session, to: &[(String, String)]) -> Result<()> {
        let url = self.link("admit")?;
        post(session, &self.chain_id, &url, &admit_body(&self.me, &self.cb, to)).await?;
        Ok(())
    }

    /// Organiser: let everyone in the lobby in.
    pub async fn admit_all(&self, session: &Session) -> Result<()> {
        let url = self.link("admitAll")?;
        post(session, &self.chain_id, &url, &admit_all_body(&self.me, &self.cb, &uuid_v4())).await?;
        Ok(())
    }

    pub async fn keepalive(&self, session: &Session) -> Result<()> {
        let url = self.acceptance.as_ref().and_then(|a| a.links.get("callLeg")?.as_str()).ok_or(Error::Other("call: no callLeg link".into()))?;
        post(session, &self.chain_id, url, &keepalive_body()).await?;
        Ok(())
    }

    /// Hang up / leave (204).
    pub async fn leave(&self, session: &Session) -> Result<()> {
        let url = self.link("leave")?;
        post(session, &self.chain_id, &url, &leave_body(&self.me)).await?;
        Ok(())
    }
}

// ---- HTTP ----

/// MT `schedulingService/create`: a new Meet now meeting with its chat thread.
pub async fn create_meet_now(session: &Session, subject: &str) -> Result<MeetNow> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let resp = session
        .http()
        .post(format!("{base}/beta/me/calendarEvents/privateMeeting/schedulingService/create"))
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", &skype.token)
        .json(&meet_now_body(subject))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("mt schedulingService/create", status.as_u16(), resp.text().await?));
    }
    parse_meet_now(&resp.json().await?)
}

/// POST to `calling_conversationServiceUrl` (epconv): creates or finds a conversation.
pub async fn epconv(session: &Session, chain_id: &str, body: &Value) -> Result<Conversation> {
    let skype = session.skype_token().await?;
    let url = skype.gtms("calling_conversationServiceUrl").ok_or(Error::Other("no calling_conversationServiceUrl".into()))?.to_string();
    let v = post(session, chain_id, &url, body).await?;
    parse_conversation(&v).ok_or(Error::Other("epconv: no conversationController".into()))
}

/// POST with the calling headers to epconv or a server link. Returns the JSON body
/// (`Null` for 202/204 and empty bodies).
pub async fn post(session: &Session, chain_id: &str, url: &str, body: &Value) -> Result<Value> {
    let skype = session.skype_token().await?;
    let resp = session
        .http()
        .post(url)
        .header("X-Skypetoken", &skype.token)
        .header("X-Microsoft-Skype-Client", CLIENT)
        .header("X-Microsoft-Skype-Chain-ID", chain_id)
        .header("X-Microsoft-Skype-Message-ID", uuid_v4())
        .header("X-MS-Migration", "True")
        .json(body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(Error::Status("calling", status.as_u16(), text));
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// One broker long-poll (`links.subscribe`, held about 20 s, answered 202). Returns the
/// next URL to poll. The web client keeps this going for the whole call.
pub async fn subscribe(session: &Session, chain_id: &str, url: &str) -> Result<String> {
    let skype = session.skype_token().await?;
    let resp = session
        .http()
        .get(url)
        .timeout(std::time::Duration::from_secs(60))
        .header("X-Skypetoken", &skype.token)
        .header("X-Microsoft-Skype-Client", CLIENT)
        .header("X-Microsoft-Skype-Chain-ID", chain_id)
        .header("X-Microsoft-Skype-Message-ID", uuid_v4())
        .send()
        .await?;
    let status = resp.status();
    let v: Value = serde_json::from_str(&resp.text().await?).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(Error::Status("broker subscribe", status.as_u16(), v.to_string()));
    }
    if v.get("message").and_then(Value::as_str).is_some_and(|m| !m.is_empty()) {
        log::debug!("broker message: {v}");
    }
    Ok(v.get("nextSubscribeUrl").and_then(Value::as_str).unwrap_or(url).to_string())
}

// ---- SDP offer ----

/// 32 uppercase hex, fresh per call.
pub fn media_leg_id() -> String {
    uuid_v4().replace('-', "").to_uppercase()
}

/// SHA-256 fingerprint (`AA:BB:…`) of a freshly generated self-signed DTLS certificate,
/// for an offer without a media stack. With media, `teams-media` owns the certificate.
pub fn dtls_fingerprint() -> Result<String> {
    let cert = rcgen::generate_simple_self_signed(vec!["parley".to_string()]).map_err(|e| Error::Other(e.to_string()))?;
    Ok(fingerprint(cert.cert.der()))
}

fn fingerprint(der: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// A UDP socket on the LAN address the default route uses, for our one host candidate.
pub fn host_candidate_socket() -> std::io::Result<UdpSocket> {
    let probe = UdpSocket::bind("0.0.0.0:0")?;
    // No packet is sent: connect() only picks the route and so the source address.
    probe.connect("1.1.1.1:53")?;
    UdpSocket::bind((probe.local_addr()?.ip(), 0))
}

pub struct OfferParams {
    pub ip: IpAddr,
    pub port: u16,
    pub ufrag: String,
    pub pwd: String,
    pub fingerprint: String,
    /// Our audio SSRC (mid 0's `x-ssrc-range`), the one the media stack sends with.
    pub audio_ssrc: u32,
    /// Our screenshare SSRC on mid 11 and its RTX SSRC (`ssrc-group:FID`, like the browser).
    pub share_ssrc: u32,
    pub share_rtx_ssrc: u32,
    /// The first of mid 1's 100 SSRCs (`x-ssrc-range`), our camera's stream; its RTX is
    /// [`OfferParams::camera_rtx_ssrc`].
    pub camera_ssrc: u32,
}

impl OfferParams {
    /// Fresh ICE credentials (4 and 24 characters, like the browser's).
    pub fn new(ip: IpAddr, port: u16, fingerprint: String) -> Self {
        Self { ip, port, ufrag: ice_chars(4), pwd: ice_chars(24), fingerprint, audio_ssrc: rand::random(), share_ssrc: rand::random(), share_rtx_ssrc: rand::random(), camera_ssrc: rand::random::<u32>() / 2 }
    }

    /// Inside mid 1's range, 50 above the stream, as the MP numbers its own (`ssrc-group:FID
    /// 1001 1051` in its answer).
    pub fn camera_rtx_ssrc(&self) -> u32 {
        self.camera_ssrc + 50
    }
}

fn ice_chars(n: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    (0..n).map(|_| ALPHABET[rand::random::<u8>() as usize % ALPHABET.len()] as char).collect()
}

/// Our MS-SDP offer, in the web client's 13-line shape (§7): audio, 6 video slots (our camera
/// + 5 receive), 4 receive-only video, screen sharing, data. One host candidate on mid 0, no
/// trickle. Codecs are trimmed to what M10+ will really do: Opus/G.711/G.722 and H.264.
pub fn offer_sdp(p: &OfferParams) -> String {
    let (ip, port) = (p.ip, p.port);
    let cname = ice_chars(16);
    let mut s = format!(
        "v=0\r\no=- {} 2 IN IP4 127.0.0.1\r\ns=-\r\nb=CT:4000\r\nt=0 0\r\na=msid-semantic: WMS *\r\na=group:BUNDLE 0 1 2 3 4 5 6 7 8 9 10 11 12\r\n",
        rand::random::<u32>() as u64 * 1000
    );
    let common = |mid: usize, dir: &str, label: &str| {
        format!(
            "a=setup:actpass\r\na=mid:{mid}\r\na={dir}\r\na=ice-ufrag:{}\r\na=ice-pwd:{}\r\na=fingerprint:sha-256 {}\r\na=rtcp-mux\r\na=label:{label}\r\n",
            p.ufrag, p.pwd, p.fingerprint
        )
    };
    // mid 0: audio, the only line with a candidate.
    let ssrc = p.audio_ssrc;
    s += &format!("m=audio {port} RTP/SAVP 111 9 0 8 13 126\r\nc=IN IP4 {ip}\r\na=x-signaling-fb:* x-message app recv:dsh\r\na=x-ssrc-range:{ssrc}-{ssrc}\r\n");
    s += "a=rtpmap:111 opus/48000/2\r\na=rtpmap:9 G722/8000\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:8 PCMA/8000\r\na=rtpmap:13 CN/8000\r\na=rtpmap:126 telephone-event/8000\r\n";
    s += &format!("a=fmtp:111 minptime=10;useinbandfec=1\r\na=rtcp:{port}\r\na=rtcp-fb:111 transport-cc\r\n");
    s += "a=extmap:2 http:\\\\www.webrtc.org\\experiments\\rtp-hdrext\\abs-send-time\r\na=extmap:3 http:\\\\www.ietf.org\\id\\draft-holmer-rmcat-transport-wide-cc-extensions-01\r\na=extmap:4 urn:ietf:params:rtp-hdrext:sdes:mid\r\n";
    s += &common(0, "sendrecv", "main-audio");
    s += &format!("a=candidate:{} 1 udp 2122194687 {ip} {port} typ host\r\n", rand::random::<u32>());
    s += &format!("a=ssrc:{ssrc} cname:{cname}\r\n");
    // mids 1–12: video slots, receive-only video, sharing, data.
    for mid in 1..=11 {
        let (dir, label) = match mid {
            7..=10 => ("recvonly", "main-video"),
            11 => ("sendrecv", "applicationsharing-video"),
            _ => ("sendrecv", "main-video"),
        };
        let (first, last) = match mid {
            7..=10 => (1, 1),
            1 => (p.camera_ssrc, p.camera_ssrc + 99), // the web client's simulcast range
            11 => (p.share_ssrc, p.share_ssrc),
            _ => {
                let x = rand::random::<u32>();
                (x, x)
            }
        };
        s += &format!("m=video {port} RTP/SAVP 102 108 116 103 106 117\r\nc=IN IP4 {ip}\r\na=x-signaling-fb:* x-message app send:src recv:src,vc\r\na=x-ssrc-range:{first}-{last}\r\n");
        s += "a=rtpmap:102 H264/90000\r\na=rtpmap:108 H264/90000\r\na=rtpmap:116 H264/90000\r\na=rtpmap:103 rtx/90000\r\na=rtpmap:106 rtx/90000\r\na=rtpmap:117 rtx/90000\r\n";
        s += "a=fmtp:102 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=64001f\r\na=fmtp:108 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f\r\na=fmtp:116 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=4d001f\r\n";
        s += "a=fmtp:103 apt=102\r\na=fmtp:106 apt=108\r\na=fmtp:117 apt=116\r\n";
        s += &format!("a=rtcp:{port}\r\na=rtcp-fb:* goog-remb\r\na=rtcp-fb:* transport-cc\r\na=rtcp-fb:* ccm fir\r\na=rtcp-fb:* nack\r\na=rtcp-fb:* nack pli\r\n");
        s += "a=extmap:2 http:\\\\www.webrtc.org\\experiments\\rtp-hdrext\\abs-send-time\r\na=extmap:3 http:\\\\www.ietf.org\\id\\draft-holmer-rmcat-transport-wide-cc-extensions-01\r\na=extmap:4 urn:ietf:params:rtp-hdrext:sdes:mid\r\n";
        // The web client's ids: simulcast layers on mid 1 are told apart by RID, not SSRC.
        s += "a=extmap:10 urn:ietf:params:rtp-hdrext:sdes:rtp-stream-id\r\na=extmap:11 urn:ietf:params:rtp-hdrext:sdes:repaired-rtp-stream-id\r\n";
        s += &common(mid, dir, label);
        s += "a=rtcp-rsize\r\n";
        match mid {
            // Like the browser, whose rid layers have no SSRC in its SDP: a placeholder.
            1 => s += &format!("a=ssrc:{first} fake_attribute:fake_value\r\n"),
            11 => {
                let rtx = p.share_rtx_ssrc;
                s += &format!("a=ssrc:{first} cname:{cname}\r\na=ssrc:{rtx} cname:{cname}\r\na=ssrc-group:FID {first} {rtx}\r\n");
            }
            _ => s += &format!("a=ssrc:{first} cname:{cname}\r\n"),
        }
    }
    let ssrc: u32 = rand::random();
    s += &format!("m=x-data {port} RTP/SAVP 127 126\r\nc=IN IP4 {ip}\r\na=x-data-protocol:sctp\r\na=x-ssrc-range:{ssrc}-{ssrc}\r\n");
    s += "a=rtpmap:127 x-data/90000\r\na=rtpmap:126 rtx/90000\r\na=fmtp:126 apt=127\r\n";
    s += &common(12, "sendrecv", "data");
    s += "a=sctp-port:5000\r\na=max-message-size:262144\r\n";
    s
}

/// `a=candidate` lines of an SDP (for logging the MP's answer).
pub fn sdp_candidates(sdp: &str) -> Vec<&str> {
    sdp.lines().filter_map(|l| l.strip_prefix("a=candidate:")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SURL: &str = "https://pub-ent-xx-01-f.trouter.teams.microsoft.com:3443/v4/f/AbCd/";

    fn me() -> Me {
        Me {
            mri: "8:orgid:00000000-0000-0000-0000-00000000000a".into(),
            display_name: "Test User".into(),
            endpoint_id: "00000000-0000-0000-0000-0000000000e1".into(),
            participant_id: "00000000-0000-0000-0000-0000000000p1".into(),
        }
    }

    fn meeting() -> MeetingRef {
        MeetingRef {
            thread_id: "19:meeting_X@thread.v2".into(),
            tenant_id: "t".into(),
            organizer_id: "o".into(),
            meeting_code: Some("3149000000000000".into()),
            passcode: Some("Ab12".into()),
        }
    }

    fn is_link(v: &Value, kind: &str) -> bool {
        let s = v.as_str().unwrap_or("");
        let re = regex::Regex::new(&format!(r"^{}callAgent/sess/[0-9a-f]{{8}}/{kind}/$", regex::escape(SURL))).unwrap();
        re.is_match(s)
    }

    #[test]
    fn callback_links_and_paths() {
        let cb = Callbacks::new(SURL.trim_end_matches('/'), "sess");
        let l = cb.link("call/acceptance");
        assert!(is_link(&json!(l), "call/acceptance"), "{l}");
        assert_ne!(cb.link("call/end"), cb.link("call/end"), "each link has its own cause id");
        assert_eq!(
            parse_callback_path("/v4/f/AbCd/callAgent/1be7b31a-672c/0ad04e1c/call/acceptance/"),
            Some(("1be7b31a-672c".into(), "call/acceptance".into()))
        );
        // The web client's own updateMediaDescriptions link has no trailing slash.
        assert_eq!(parse_callback_path("/v4/f/A/callAgent/s/12345678/call/updateMediaDescriptions").unwrap().1, "call/updateMediaDescriptions");
        assert_eq!(parse_callback_path("/v4/f/AbCd/"), None);
        assert_eq!(parse_callback_path("/v4/f/AbCd/messaging"), None);
    }

    #[test]
    fn acceptance_is_acknowledged_in_the_reply() {
        // Capture d, redacted.
        let req = json!({"id": 999444451, "method": "POST",
            "url": "/v4/f/AbCd/callAgent/sess/0ad04e1c/call/acceptance/",
            "headers": {"X-Microsoft-Skype-Chain-ID": "chain", "X-Microsoft-Skype-Message-ID": "msg", "MS-CV": "cv.1",
                "trouter-request": "{\"id\":\"r\"}", "X-Microsoft-Skype-Content-Encoding": "gzip"},
            "body": ""});
        let r = callback_reply(SURL, &req);
        assert_eq!(r["id"], 999444451);
        assert_eq!(r["status"], 200);
        assert_eq!(r["headers"]["X-Microsoft-Skype-Chain-ID"], "chain");
        assert_eq!(r["headers"]["X-Microsoft-Skype-Message-ID"], "msg");
        assert_eq!(r["headers"]["MS-CV"], "cv.1");
        let body: Value = serde_json::from_str(r["body"].as_str().unwrap()).unwrap();
        let links = body["callAcceptanceAcknowledgement"]["links"].as_object().unwrap();
        assert_eq!(links.len(), 7);
        assert!(is_link(&links["mediaRenegotiation"], "call/mediaRenegotiation"));
        assert!(is_link(&links["updateMediaDescriptions"], "call/updateMediaDescriptions"));

        // Anything else: a plain 200 with an empty body.
        let other = json!({"id": 5, "url": "/v4/f/AbCd/callAgent/sess/12caf47f/conversation/rosterUpdate/", "headers": {"X-Microsoft-Skype-Chain-ID": "chain"}});
        let r = callback_reply(SURL, &other);
        assert_eq!(r["body"], "");
        assert!(r["headers"].get("X-Microsoft-Skype-Chain-ID").is_none());
    }

    #[test]
    fn meet_now_create_and_parse() {
        assert_eq!(meet_now_body("probe")["meetingType"], "MeetNow");
        // MT schedulingService/create 201, redacted.
        let resp = json!({"value": {"subject": "probe", "groupContext": {"threadId": "19:meeting_Yj@thread.v2"},
            "meetingUrl": "https://api.scheduler.teams.microsoft.com/teams/t/o/19_meeting_Yj@thread.v2/0",
            "links": {"join": "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Yj%40thread.v2/0?context=%7b%7d",
                "shortJoinUrl": "https://teams.microsoft.com/meet/3149892900000000?p=Pq9xYz12"}}});
        let m = parse_meet_now(&resp).unwrap();
        assert_eq!(m.thread_id, "19:meeting_Yj@thread.v2");
        assert_eq!(m.meeting_code, "3149892900000000");
        assert_eq!(m.passcode, "Pq9xYz12");
        assert!(m.join_url.contains("meetup-join"));
        assert!(parse_meet_now(&json!({"value": {}})).is_err());
    }

    #[test]
    fn meeting_from_join_links() {
        let (tid, oid) = ("11111111-2222-3333-4444-555555555555", "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
        // The calendar / CSA shape (teams4.har), lowercase percent-encoding.
        let encoded = format!(
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_NjE2ZTk0YjMt%40thread.v2/0?context=%7b%22Tid%22%3a%22{tid}%22%2c%22Oid%22%3a%22{oid}%22%7d"
        );
        // Pasted in a message.
        let plain = format!("https://teams.microsoft.com/l/meetup-join/19:meeting_NjE2ZTk0YjMt@thread.v2/0?context={{\"Tid\":\"{tid}\",\"Oid\":\"{oid}\"}}");
        for link in [&encoded, &plain] {
            let m = meeting_from_join_url(link, "fallback").unwrap_or_else(|| panic!("{link}"));
            assert_eq!(m.thread_id, "19:meeting_NjE2ZTk0YjMt@thread.v2");
            assert_eq!((m.tenant_id.as_str(), m.organizer_id.as_str()), (tid, oid));
            assert_eq!((m.meeting_code, m.passcode), (None, None));
        }
        let no_tid = format!("https://teams.microsoft.com/l/meetup-join/19%3ameeting_X%40thread.v2/0?context=%7b%22Oid%22%3a%22{oid}%22%7d");
        assert_eq!(meeting_from_join_url(&no_tid, "fallback").unwrap().tenant_id, "fallback");
        let refused = [
            format!("https://teams.microsoft.com/l/meetup-join/19%3ameeting_X%40thread.v2/0?context=%7b%22Tid%22%3a%22{tid}%22%7d"),
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_X%40thread.v2/0".into(),
            format!("https://teams.microsoft.com/l/meetup-join/19%3axyz%40thread.tacv2/1730000000000?context=%7b%22Tid%22%3a%22{tid}%22%2c%22Oid%22%3a%22{oid}%22%7d"),
            format!("https://evil.example/l/meetup-join/19%3ameeting_X%40thread.v2/0?context=%7b%22Oid%22%3a%22{oid}%22%7d"),
            format!("http://teams.microsoft.com/l/meetup-join/19%3ameeting_X%40thread.v2/0?context=%7b%22Oid%22%3a%22{oid}%22%7d"),
            format!("https://teams.microsoft.com/l/chat/19%3ameeting_X%40thread.v2/0?context=%7b%22Oid%22%3a%22{oid}%22%7d"),
            "https://teams.microsoft.com/meet/3149000000000000?p=Ab12".into(),
            "not a url".into(),
        ];
        for link in &refused {
            assert!(meeting_from_join_url(link, "t").is_none(), "{link}");
        }
    }

    #[test]
    fn dev_meeting_restore() {
        // chatsvc conversation list and GET /v1/threads/<id>, redacted.
        let list = json!({"conversations": [
            {"id": "19:abc@thread.v2", "threadProperties": {"topic": "msteams-rework dev meeting", "threadType": "chat"}},
            {"id": "19:meeting_Yj@thread.v2", "threadProperties": {"topic": "msteams-rework dev meeting", "threadType": "meeting"}},
            {"id": "19:meeting_Zz@thread.v2", "threadProperties": {"topic": "Standup", "threadType": "meeting"}},
            {"id": "8:orgid:x"}]});
        assert_eq!(find_meeting_threads(&list, DEV_MEETING_TOPIC), ["19:meeting_Yj@thread.v2"]);
        assert!(find_meeting_threads(&json!({}), DEV_MEETING_TOPIC).is_empty());

        let meeting = json!({"subject": DEV_MEETING_TOPIC, "meetingType": "MeetNow", "meetingData": null,
            "meetingJoinUrl": "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Yj%40thread.v2/0?context=%7b%7d"});
        let thread = json!({"id": "19:meeting_Yj@thread.v2", "type": "Thread",
            "properties": {"threadType": "meeting", "topic": DEV_MEETING_TOPIC, "meeting": meeting.to_string()}});
        let file = dev_meeting_from_thread(&thread).unwrap();
        assert_eq!(file["threadId"], "19:meeting_Yj@thread.v2");
        assert!(file["joinUrl"].as_str().unwrap().contains("meetup-join"));
        assert!(file.get("meetingCode").is_none());
        assert!(dev_meeting_from_thread(&json!({"id": "19:x", "properties": {}})).is_err());
    }

    #[test]
    fn epconv_meeting_body_shape() {
        let cb = Callbacks::new(SURL, "sess");
        let b = epconv_meeting_body(&me(), &cb, &meeting());
        assert!(b.get("callInvitation").is_none());
        assert!(b["participants"].get("to").is_none());
        assert_eq!(b["groupChat"], json!({"threadId": "19:meeting_X@thread.v2", "messageId": "0"}));
        assert_eq!(b["meetingInfo"], json!({"tenantId": "t", "organizerId": "o"}));
        assert_eq!(b["endpointCapabilities"], 73463);
        assert_eq!(b["clientEndpointCapabilities"], 114259690);
        let links = b["conversationRequest"]["links"].as_object().unwrap();
        assert_eq!(links.len(), 6);
        assert!(is_link(&links["conversationUpdate"], "conversation/conversationUpdate"));
        assert!(is_link(&b["conversationRequest"]["roster"]["rosterUpdate"], "conversation/rosterUpdate"));
        assert_eq!(b["participants"]["from"]["participantId"], me().participant_id);
    }

    #[test]
    fn join_and_test_call_bodies() {
        let cb = Callbacks::new(SURL, "sess");
        let m = meeting();
        let j = call_body(&me(), &cb, &Target::Meeting(&m), "v=0\r\n", "8A04");
        assert_eq!(j["conversationRequest"]["links"].as_object().unwrap().len(), 9);
        assert_eq!(j["participants"]["to"], json!([]));
        assert_eq!(j["meetingData"], json!({"meetingCode": "3149000000000000", "passcode": "Ab12"}));
        assert_eq!(j["endpointState"]["endpointProperties"]["preheatProperties"], 1);
        let inv = &j["callInvitation"];
        assert_eq!(inv["callModalities"], json!(["Audio", "ScreenViewer"]));
        assert_eq!(inv["mediaContent"]["contentType"], "application/sdp-ngc-1.0");
        assert_eq!(inv["mediaContent"]["blob"], "v=0\r\n");
        assert_eq!(inv["mediaContent"]["mediaLegId"], "8A04");
        assert_eq!(inv["mediaContent"]["mediaDescriptions"]["descriptions"].as_array().unwrap().len(), 7);
        assert!(is_link(&inv["links"]["acceptance"], "call/acceptance"));
        assert!(is_link(&inv["clientContentForMediaController"]["csrcInfo"], "call/csrcInfo"));
        assert!(j["conversationRequest"].get("scenario").is_none());

        let t = call_body(&me(), &cb, &Target::TestCall, "v=0\r\n", "8A04");
        assert_eq!(t["conversationRequest"]["scenario"], "UserInitiatedTestCall");
        assert_eq!(t["groupChat"], Value::Null);
        assert_eq!(t["meetingInfo"], Value::Null);
        assert_eq!(t["endpointState"]["endpointStateSequenceNumber"], 1);

        let add = add_bot_body(&me(), &cb, ECHO_BOT);
        assert_eq!(add["participants"]["to"][0]["id"], ECHO_BOT);
        assert_eq!(add["groupChat"]["threadId"], "19:00000000-0000-0000-0000-00000000000a_cf28171e-fcfd-47e4-a1d6-79460b0b3ca0@unq.gbl.spaces");
        assert_eq!(add["links"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn in_call_bodies() {
        let s = endpoint_state_body(&me(), 1, None);
        assert_eq!(s["endpointState"], json!({"endpointStateSequenceNumber": 1, "endpointProperties": {"preheatProperties": 0}}));
        let s = endpoint_state_body(&me(), 2, Some(true));
        assert_eq!(s["endpointState"]["state"], json!({"isMuted": true}));
        assert_eq!(s["from"]["id"], me().mri);
        let l = leave_body(&me());
        assert_eq!(l["callTransactionEnd"]["phrase"], "CallEndReasonLocalUserInitiated");
        assert_eq!(l["conversationTransactionEnd"]["code"], 0);
        assert_eq!(keepalive_body(), json!({"callParticipantUpdate": {}}));
    }

    #[test]
    fn share_bodies() {
        // Capture c: start share = updateParticipantProperties, then mid 11 sendonly.
        let b = screen_sharer_body(&me(), &Callbacks::new(SURL, "sess"));
        assert_eq!(b["from"], json!({"id": me().mri, "endpointId": me().endpoint_id, "participantId": me().participant_id}));
        assert_eq!(b["to"][0]["propertyBag"], json!({"screenSharerAttributes": {"sequenceNumber": 1, "value": {"source": 1}}}));
        assert!(is_link(&b["links"]["updateParticipantPropertiesStatus"], "conversation/updateParticipantPropertiesStatus"));
        assert_eq!(b["operationId"].as_str().unwrap().len(), 36);
        let on = media_descriptions_body(false, true, "p1;ss_1", 2);
        let md = &on["UpdateMediaDescriptions"]["mediaDescriptions"];
        assert_eq!(md["negotiationTag"], "p1;ss_1");
        assert_eq!(md["requestId"], 2);
        let d = md["descriptions"].as_array().unwrap();
        assert_eq!(d.len(), 7);
        assert_eq!(d[0], json!({"mid": "1", "direction": "recvonly"}));
        assert_eq!(d[6], json!({"mid": "11", "direction": "sendonly", "label": "applicationsharing-video"}));
        let off = media_descriptions_body(false, false, "p1;ss_1", 3);
        assert_eq!(off["UpdateMediaDescriptions"]["mediaDescriptions"]["descriptions"][6], json!({"mid": "11", "direction": "recvonly"}));
    }

    #[test]
    fn camera_bodies() {
        // Capture a: applyChannelParameters on mid 1, its mediaParameter a JSON string.
        let caps = camera_caps_body(1);
        let m = &caps["applyChannelParameters"]["multiChannelParameter"];
        assert_eq!(m["mids"], json!(["1"]));
        let inner: Value = serde_json::from_str(m["mediaParameter"].as_str().unwrap()).unwrap();
        assert_eq!(inner["maxVideoSendCapabilities"]["caps"],
            json!({"max-width": 1280, "max-height": 1280, "max-fps": 30, "max-streams": 1, "max-layers": 1, "sequence-number": 1}));
        // Camera on: mid 1 sendrecv + main-video, the rest receive only (capture a, exactly).
        let on = media_descriptions_body(true, false, "p1;v_1", 2);
        let md = &on["UpdateMediaDescriptions"]["mediaDescriptions"];
        assert_eq!(md["negotiationTag"], "p1;v_1");
        assert_eq!(md["descriptions"], json!([{"mid": "1", "direction": "sendrecv", "label": "main-video"},
            {"mid": "2", "direction": "recvonly"}, {"mid": "3", "direction": "recvonly"}, {"mid": "4", "direction": "recvonly"},
            {"mid": "5", "direction": "recvonly"}, {"mid": "6", "direction": "recvonly"}, {"mid": "11", "direction": "recvonly"}]));
        // Camera off: mid 1 recvonly without a label.
        let off = media_descriptions_body(false, false, "p1;v_1", 3);
        assert_eq!(off["UpdateMediaDescriptions"]["mediaDescriptions"]["descriptions"][0], json!({"mid": "1", "direction": "recvonly"}));
        // Camera and share together: both lines send.
        let both = media_descriptions_body(true, true, "p1;ss_2", 4);
        let d = both["UpdateMediaDescriptions"]["mediaDescriptions"]["descriptions"].as_array().unwrap().clone();
        assert_eq!((d[0]["direction"].clone(), d[6]["direction"].clone()), (json!("sendrecv"), json!("sendonly")));
    }

    #[test]
    fn parses_control_video_streaming() {
        // The web client's handler (P:77698): `controlInfo[0]` with `fmtParamsList` or `fmtParams`.
        let list = json!({"controlVideoStreaming": {"sequenceNumber": 3, "controlInfo": [{"sourceId": 202,
            "fmtParamsList": ["max-fs=3600;max-fps=3000;ssrc=1001", "max-fs=920;max-fps=1500;ssrc=1002"]}]}});
        assert_eq!(control_video_streaming(&list), vec![(202, vec!["max-fs=3600;max-fps=3000;ssrc=1001".to_string(), "max-fs=920;max-fps=1500;ssrc=1002".to_string()])]);
        let one = json!({"controlVideoStreaming": {"controlInfo": {"sourceId": "202", "fmtParams": "max-fs=920;KeyFrame=1"}}});
        assert_eq!(control_video_streaming(&one), vec![(202, vec!["max-fs=920;KeyFrame=1".to_string()])]);
        assert!(control_video_streaming(&json!({})).is_empty());
    }

    #[test]
    fn parses_conversation_and_acceptance() {
        // Join 200, redacted.
        let conv = json!({"conversationController": "https://fp/conv/X?i=1&e=2", "state": {"conversationType": "scheduledMeeting"},
            "links": {"leave": "https://fp/conv/X/leave?i=1&e=2", "updateEndpointState": "https://fp/conv/X/updateEndpointState?i=1&e=2"},
            "roster": {"participants": {}, "type": "Delta", "sequenceNumber": 0}});
        let c = parse_conversation(&conv).unwrap();
        assert_eq!(c.conversation_type, "scheduledMeeting");
        assert_eq!(c.link("leave"), Some("https://fp/conv/X/leave?i=1&e=2"));
        assert!(parse_conversation(&json!({})).is_none());

        // call/acceptance (capture d), redacted.
        let acc = json!({"callAcceptance": {"acceptedCallModalities": [],
            "links": {"callLeg": "https://fp/cc/v1/active/C/13/a3/764?i=1", "acknowledgement": "https://fp/ack"},
            "mediaContent": {"contentType": "application/sdp-ngc-1.0",
                "blob": "v=0\r\na=setup:passive\r\na=candidate:1 1 UDP 54001663 192.0.2.1 3480 typ relay raddr 10.0.0.1 rport 3480 MTURNID 1\r\n",
                "fromMixer": true, "skipIceReinvite": true},
            "callKeepAliveInterval": 2700},
            "debugContent": {"MPInstanceServiceUri": "https://mp.example:10023/mediaprocessor/v1"}});
        let a = parse_acceptance(&acc).unwrap();
        assert_eq!(a.keepalive_secs, 2700);
        assert_eq!(a.links["callLeg"], "https://fp/cc/v1/active/C/13/a3/764?i=1");
        assert_eq!(sdp_candidates(&a.answer_sdp).len(), 1);
        assert!(a.media_processor.contains("mediaprocessor"));
    }

    #[test]
    fn parses_roster() {
        // rosterUpdate (capture d), redacted.
        let r = json!({"type": "Delta", "sequenceNumber": 2, "participants": {
            "8:orgid:a": {"version": 2, "state": "active", "details": {"id": "8:orgid:a", "displayName": "Test User"},
                "endpoints": {"e1": {"call": {"mediaStreams": [{"type": "audio", "sourceId": 201, "direction": "sendrecv"},
                        {"type": "video", "sourceId": 202, "direction": "recvonly"},
                        {"type": "applicationsharing-video", "sourceId": 212, "direction": "sendonly"}]},
                    "participantId": "p1", "endpointState": {"endpointStateSequenceNumber": 2, "state": {"isMuted": true}}}}},
            "8:orgid:b": {"details": {"displayName": "Gone"}, "endpoints": {"e2": {"participantId": "p2"}}}}});
        let mut p = parse_roster(&r);
        p.sort_by(|a, b| a.mri.cmp(&b.mri));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].name, "Test User");
        assert_eq!(p[0].endpoints[0], Endpoint { id: "e1".into(), participant_id: "p1".into(), in_call: true, in_lobby: false, muted: Some(true), sharing: true, video: None, share: Some(212), share_request: None, audio: Some(201) });
        assert!(p[0].present());
        assert!(!p[1].present());
        assert!(parse_roster(&json!({})).is_empty());
    }

    #[test]
    fn parses_raised_hands() {
        // rosterUpdate after a raise (capture d), redacted: `publishedStates` is per participant.
        let r = json!({"participants": {"8:orgid:a": {"details": {"displayName": "A"}, "endpoints": {"e1": {"call": {}}},
            "publishedStates": [{"typeRank": 33233, "stateType": "raiseHands", "content": {"skinTone": 0}, "stateId": "2ecf5ce2"}]}}});
        assert_eq!(parse_roster(&r)[0].hand, Some(Hand { rank: 33233, state_id: "2ecf5ce2".into() }));
        // Lowered: the next delta has no `publishedStates`.
        let lowered = json!({"participants": {"8:orgid:a": {"details": {"displayName": "A"}, "endpoints": {"e1": {"call": {}}}}}});
        assert_eq!(parse_roster(&lowered)[0].hand, None);
        let other = json!({"participants": {"8:orgid:a": {"publishedStates": [{"stateType": "other", "stateId": "x"}]}}});
        assert_eq!(parse_roster(&other)[0].hand, None);
        assert_eq!(parse_publish_state(&json!({"publishStateResponse": {"typeRank": 35845, "stateId": "fe06bb3d"}})).as_deref(), Some("fe06bb3d"));
    }

    #[test]
    fn hand_and_reaction_bodies_have_the_web_shape() {
        let m = me();
        // Capture a, verbatim apart from our identity.
        assert_eq!(
            raise_hand_body(&m, 1),
            json!({"from": m.json(), "publishedState": {"content": {"skinTone": 0}, "level": "user", "stateType": "raiseHands", "sequenceNumber": 1}})
        );
        assert_eq!(remove_state_body(&m, 2, &["fe06bb3d"]), json!({"from": m.json(), "sequenceNumber": 2, "scope": "specified", "stateIds": ["fe06bb3d"]}));
        let r = reaction_body(&m, "applause");
        let c = &r["messageContent"][0];
        assert_eq!((c["type"].as_str(), c["scope"].as_str(), c["to"].as_array().map(Vec::len)), (Some("Reaction"), Some("all"), Some(0)));
        assert_eq!(c["payload"]["values"][0]["name"], "applause");
        assert_eq!(c["payload"]["values"][0]["count"], 1);
        assert_eq!(c["payload"]["values"][0]["attributes"], json!({"skinTone": 0}));
        assert_eq!(c["operationId"].as_str().map(str::len), Some(36));
        assert_eq!(r["from"], m.json());
    }

    #[test]
    fn parses_reactions() {
        // receiveMessage (capture d), redacted.
        let v = json!({"from": {"endpointId": "d230", "participantId": "126d", "id": "8:orgid:a", "displayName": "A"},
            "type": "Reaction", "payload": {"values": [{"name": "applause", "count": 1, "attributes": {"skinTone": "0"}}]}, "operationId": "ba97"});
        assert_eq!(parse_reactions(&v), vec![Reaction { mri: "8:orgid:a".into(), endpoint_id: "d230".into(), name: "applause".into() }]);
        assert!(parse_reactions(&json!({"type": "Text", "payload": {"values": [{"name": "x"}]}})).is_empty());
    }

    #[test]
    fn roster_deltas_merge() {
        let p = |mri: &str, in_call: bool, muted: Option<bool>| Participant {
            mri: mri.into(),
            name: mri.to_uppercase(),
            state: "active".into(),
            endpoints: vec![Endpoint { id: "e".into(), participant_id: "p".into(), in_call, in_lobby: false, muted, sharing: false, video: None, share: None, share_request: None, audio: None }],
            hand: None,
        };
        let mut roster = vec![];
        merge_roster(&mut roster, vec![p("8:me", true, None)]);
        merge_roster(&mut roster, vec![p("28:bot", true, None)]);
        merge_roster(&mut roster, vec![p("8:me", true, Some(true))]);
        assert_eq!(roster.len(), 2);
        assert_eq!(roster.iter().find(|q| q.mri == "8:me").unwrap().endpoints[0].muted, Some(true));
        merge_roster(&mut roster, vec![p("28:bot", false, None)]);
        assert_eq!(roster.iter().map(|q| q.mri.as_str()).collect::<Vec<_>>(), ["8:me"]);
    }

    #[test]
    fn parses_root_events() {
        use base64::Engine;
        use std::io::Write;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(br#"{"correlationId":"chain","conversationController":"https://fp/conv/X"}"#).unwrap();
        let cp = base64::engine::general_purpose::STANDARD.encode(gz.finish().unwrap());
        let (evt, payload) = parse_root_event(&json!({"evt": 115, "cp": cp})).unwrap();
        assert_eq!(evt, 115);
        assert_eq!(payload["correlationId"], "chain");
        assert!(parse_root_event(&json!({"resourceType": "NewMessage"})).is_none());
    }

    #[test]
    fn share_takeover_from_the_roster() {
        // Our endpoint's share stream, as A saw it in the live takeover run (§25).
        let roster = |direction: &str, md: u64| {
            parse_roster(&json!({"participants": {"8:orgid:a": {"endpoints": {"00000000-0000-0000-0000-0000000000e1": {"call": {"mediaStreams": [
                {"type": "applicationsharing-video", "sourceId": 212, "direction": direction, "mdRequestId": md}]}}}}}}))
        };
        let mut call = Call::new(me(), SURL);
        assert!(!call.share_taken_over(&roster("recvonly", 1)), "not sharing");
        (call.sharing, call.md_request) = (true, 2);
        assert!(!call.share_taken_over(&roster("recvonly", 1)), "the roster from before our share");
        assert!(!call.share_taken_over(&roster("sendonly", 2)), "our share confirmed");
        assert!(call.share_taken_over(&roster("recvonly", 2)), "the MP flipped our share: taken over");
        assert!(!call.share_taken_over(&[]), "we are not in this delta");
    }

    #[test]
    fn presenter_on_the_stage() {
        let ep = |id: &str, share: Option<u32>| Endpoint { id: id.into(), participant_id: String::new(), in_call: true, in_lobby: false, muted: None, sharing: share.is_some(), video: None, share, share_request: None, audio: None };
        let p = |mri: &str, eps: Vec<Endpoint>| Participant { mri: mri.into(), name: String::new(), state: String::new(), endpoints: eps, hand: None };
        let roster = vec![p("a", vec![ep("a1", None)]), p("b", vec![ep("b1", None), ep("b2", Some(425))]), p("me", vec![ep("mine", Some(212))])];
        assert_eq!(presenter(&roster, "mine", false).map(|(p, s)| (p.mri.as_str(), s)), Some(("b", 425)), "another endpoint of b shares");
        assert!(presenter(&roster, "mine", true).is_none(), "we present: their (stale) share leaves the stage");
        assert!(presenter(&roster[2..], "mine", false).is_none(), "our own share is never on our stage");
    }

    #[test]
    fn call_routes_callbacks() {
        let mut call = Call::new(me(), SURL);
        let session = call.session_id.clone();
        let path = |kind: &str| format!("/v4/f/AbCd/callAgent/{session}/12345678/{kind}/");
        assert!(call.on_callback("/v4/f/AbCd/callAgent/other/12345678/call/end/", &json!({})).is_none());
        let acc = json!({"callAcceptance": {"links": {"callLeg": "https://fp/leg"}, "mediaContent": {"blob": "v=0"}, "callKeepAliveInterval": 2700}});
        assert!(matches!(call.on_callback(&path("call/acceptance"), &acc), Some(CallEvent::Accepted(_))));
        assert!(call.acceptance.is_some());
        let upd = json!({"conversationController": "https://fp/conv/X", "links": {"leave": "https://fp/leave"}});
        assert!(matches!(call.on_callback(&path("conversation/conversationUpdate"), &upd), Some(CallEvent::ConversationUpdate(_))));
        assert_eq!(call.link("leave").unwrap(), "https://fp/leave");
        let end = json!({"callEnd": {"reason": "noError", "code": 0, "subCode": 0, "phrase": "CallEndReasonLocalUserInitiated"}});
        let Some(CallEvent::Ended { code, phrase, .. }) = call.on_callback(&path("call/end"), &end) else { panic!() };
        assert_eq!((code, phrase.as_str()), (0, "CallEndReasonLocalUserInitiated"));
        assert!(matches!(call.on_callback(&path("conversation/rosterUpdate"), &json!({"participants": {}})), Some(CallEvent::Roster(v)) if v.is_empty()));
        assert!(matches!(call.on_callback(&path("conversation/receiveMessage"), &json!({})), Some(CallEvent::Reactions(v)) if v.is_empty()));
    }

    /// The lobby (§20): payload shapes from the web client's builders (`AV` admit, `GV`
    /// admitAll) and handlers (`fromRosterEndpoints`, `applyLobbyStateIfNeeded`,
    /// `handleAdmitAllStatus`, `internalHandleAdmitParticipant{Success,Failure}`).
    #[test]
    fn lobby_admit_and_wait() {
        let cb = Callbacks::new(SURL, "s");
        let admit = admit_body(&me(), &cb, &[("8:guest:x".into(), "Guest X".into())]);
        assert_eq!(admit["participants"]["from"]["id"], me().mri);
        assert_eq!(admit["participants"]["to"], json!([{"id": "8:guest:x", "displayName": "Guest X"}]));
        assert!(admit["links"]["admitSuccess"].as_str().unwrap().ends_with("/conversation/admitParticipantSuccess/"));
        assert!(admit["links"]["admitFailure"].as_str().unwrap().ends_with("/conversation/admitParticipantFailure/"));
        let all = admit_all_body(&me(), &cb, "op1");
        assert_eq!((all["operationId"].clone(), all["debugContent"]["causeId"].clone()), (json!("op1"), json!("op1")));
        assert!(all["links"]["admitAllStatus"].as_str().unwrap().ends_with("/conversation/admitAllStatus/"));
        assert!(all["participants"].get("to").is_none());

        // A roster with one person in the call, one waiting, and our own endpoint waiting.
        let r = parse_roster(&json!({"participants": {
            "8:orgid:org": {"details": {"displayName": "Organiser"}, "endpoints": {"e1": {"participantId": "p1", "call": {"mediaStreams": []}}}},
            "8:guest:x": {"details": {"displayName": "Guest X"}, "endpoints": {"e2": {"participantId": "p2", "lobby": {"mediaStreams": []}}}},
            "8:orgid:me": {"details": {"displayName": "Me"}, "endpoints": {"mine": {"participantId": "p3", "lobby": {}}}}}}));
        let mut waiting: Vec<&str> = lobby(&r).iter().map(|p| p.name.as_str()).collect();
        waiting.sort();
        assert_eq!(waiting, ["Guest X", "Me"]);
        assert_eq!(self_in_lobby(&r, "8:orgid:me", "mine"), Some(true));
        assert_eq!(self_in_lobby(&r, "8:orgid:me", "other device"), None);
        assert_eq!(self_in_lobby(&r, "8:orgid:org", "e1"), Some(false), "in the call");

        // `controllerName: "lobby"` on the acceptance puts us in the lobby.
        let acc = |name: &str| json!({"callAcceptance": {"controllerName": name, "mediaContent": {"blob": "v=0"}}});
        assert!(parse_acceptance(&acc("lobby")).unwrap().lobby);
        assert!(!parse_acceptance(&acc("conversation")).unwrap().lobby);

        let mut call = Call::new(me(), SURL);
        let session = call.session_id.clone();
        let path = |kind: &str| format!("/v4/f/AbCd/callAgent/{session}/12345678/{kind}/");
        let ok = json!({"participants": ["8:guest:x"]});
        assert!(matches!(call.on_callback(&path("conversation/admitParticipantSuccess"), &ok), Some(CallEvent::Admitted(Ok(())))));
        let failed = json!({"participants": {"8:guest:x": {"code": 404, "subCode": 0, "phrase": "Not found"}}});
        assert!(matches!(call.on_callback(&path("conversation/admitParticipantFailure"), &failed), Some(CallEvent::Admitted(Err(e))) if e == "404 Not found"));
        let all_ok = json!({"transactionResponse": {"operationId": "op1", "result": {"code": 200, "subCode": 0}}});
        assert!(matches!(call.on_callback(&path("conversation/admitAllStatus"), &all_ok), Some(CallEvent::Admitted(Ok(())))));
        let all_bad = json!({"transactionResponse": {"operationId": "op1", "result": {"code": 403, "phrase": "Forbidden"}}});
        assert!(matches!(call.on_callback(&path("conversation/admitAllStatus"), &all_bad), Some(CallEvent::Admitted(Err(e))) if e == "403 Forbidden"));

        // Rejected from the lobby: `call/end` with the lobby sub-codes.
        let denied = json!({"callEnd": {"code": 403, "subCode": 5854, "phrase": "DeniedInLobby"}});
        let Some(CallEvent::Ended { code, sub_code, phrase }) = call.on_callback(&path("call/end"), &denied) else { panic!() };
        assert_eq!(end_reason(code, sub_code, &phrase), "Sorry, but you were denied access to the meeting.");
        assert!(end_reason(408, 5855, "").starts_with("Sorry, no one has responded"));
        assert_eq!(end_reason(0, 0, "CallEndReasonLocalUserInitiated"), "the call ended (0 CallEndReasonLocalUserInitiated)");
    }

    #[test]
    fn offer_has_the_web_shape() {
        let fp = dtls_fingerprint().unwrap();
        assert_eq!(fp.len(), 32 * 3 - 1);
        assert!(fp.chars().all(|c| c == ':' || (c.is_ascii_hexdigit() && !c.is_ascii_lowercase())));
        let p = OfferParams::new("192.168.1.14".parse().unwrap(), 60469, fp.clone());
        let sdp = offer_sdp(&p);
        assert!(sdp.starts_with("v=0\r\n") && sdp.ends_with("\r\n"));
        assert!(!sdp.replace("\r\n", "").contains('\n'), "CRLF line endings only");
        assert_eq!(sdp.matches("\r\nm=").count(), 13);
        assert_eq!(sdp.matches("a=mid:").count(), 13);
        assert_eq!(sdp.matches(&format!("a=fingerprint:sha-256 {fp}")).count(), 13);
        assert_eq!(sdp.matches("a=setup:actpass").count(), 13);
        assert_eq!(sdp.matches(&format!("a=ice-ufrag:{}\r\n", p.ufrag)).count(), 13);
        assert_eq!(sdp_candidates(&sdp).len(), 1);
        assert!(sdp.contains(" udp 2122194687 192.168.1.14 60469 typ host"));
        assert!(sdp.contains("m=audio 60469 RTP/SAVP "));
        assert!(sdp.contains(&format!("a=x-ssrc-range:{0}-{0}\r\n", p.audio_ssrc)));
        assert!(sdp.contains("m=x-data 60469 RTP/SAVP 127 126\r\n"));
        assert_eq!(sdp.matches("a=label:applicationsharing-video").count(), 1);
        // Sharing: our SSRC on mid 11 and its RTX in an FID group, like the browser.
        assert!(sdp.contains(&format!("a=x-ssrc-range:{0}-{0}\r\n", p.share_ssrc)));
        assert!(sdp.contains(&format!("a=ssrc-group:FID {} {}\r\n", p.share_ssrc, p.share_rtx_ssrc)));
        // Camera: mid 1's 100-SSRC range starts at our stream; RIDs tell layers apart.
        assert!(sdp.contains(&format!("a=x-ssrc-range:{}-{}\r\n", p.camera_ssrc, p.camera_ssrc + 99)));
        assert!(sdp.contains(&format!("a=ssrc:{} fake_attribute:fake_value\r\n", p.camera_ssrc)));
        assert_eq!(sdp.matches("a=extmap:10 urn:ietf:params:rtp-hdrext:sdes:rtp-stream-id\r\n").count(), 11);
        assert_eq!(sdp.matches("a=recvonly").count(), 4);
        assert!(!sdp.contains("SAVPF") && !sdp.contains("a=crypto"));
        // The mids in mediaDescriptions (1–6, 11) must exist as video lines.
        for mid in ["1", "6", "11"] {
            assert!(sdp.contains(&format!("a=mid:{mid}\r\n")));
        }
        assert_eq!(media_leg_id().len(), 32);
        assert_eq!(p.ufrag.len(), 4);
        assert_eq!(p.pwd.len(), 24);
    }

    #[test]
    fn fingerprint_format() {
        assert_eq!(fingerprint(b""), "E3:B0:C4:42:98:FC:1C:14:9A:FB:F4:C8:99:6F:B9:24:27:AE:41:E4:64:9B:93:4C:A4:95:99:1B:78:52:B8:55");
    }
}
