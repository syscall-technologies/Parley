//! Trouter: Teams' push channel (socket.io 0.9-style framing over a WebSocket).
//!
//! Flow (observed from the web client, `/v4/c`):
//! 1. open `wss://{trouter host}/v4/c?tc=…&timeout=40&epid=…&cor_id=…&con_num=…`
//! 2. on `1::`, send `user.authenticate` with an `ic3.teams.office.com` bearer token
//! 3. on `trouter.connected`, register `surl` with the registrar so services know where to push
//! 4. acknowledge every `3:::` request (pushes), ping every 30 s
//! 5. on `trouter.message_loss`, acknowledge and resync over REST

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message as WsMessage, client::IntoClientRequest};

use crate::{Error, Result, Session, auth};

const DEFAULT_TROUTER: &str = "https://go.trouter.teams.microsoft.com";
const DEFAULT_REGISTRAR: &str = "https://teams.microsoft.com/registrar/prod/V2/registrations";
const CLIENT_VERSION: &str = "1415/26100212018";
const PING_INTERVAL: Duration = Duration::from_secs(30);
/// No frame at all for this long (pongs included) means the socket is dead.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(95);
/// Reconnect proactively so the auth token and registration (TTL 1 h) stay fresh.
const MAX_CONNECTION_AGE: Duration = Duration::from_secs(50 * 60);
const REGISTRATION_TTL_SECS: u64 = 3600;
/// The websocket handshake has no limit of its own (HTTP calls use the client's).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub enum Event {
    /// Socket up and registered (`surl` is our push address, used for presence
    /// subscriptions). Anything may have been missed while it was down: resync over REST.
    Connected { surl: String },
    /// The server dropped pushes for us: resync over REST.
    MessageLoss,
    /// A pushed resource, e.g. `NewMessage`, `MessageUpdate`, `ConversationUpdate`.
    Push(Push),
    Disconnected(String),
    /// The sign-in was revoked or expired for good; [`run`] has stopped.
    SignedOut(String),
}

/// A pushed request. `path` tells the service apart: `…/messaging` carries
/// `EventMessage`s (see [`Push::resource_type`]), `…/unifiedPresenceService` presence.
#[derive(Debug, Clone)]
pub struct Push {
    pub path: String,
    pub body: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EventMessage {
    pub resource_type: String,
    pub resource_link: String,
    pub resource: Value,
}

impl Push {
    pub fn is_presence(&self) -> bool {
        self.path.ends_with("unifiedPresenceService")
    }

    /// The `EventMessage` of a messaging push.
    pub fn event(&self) -> Option<EventMessage> {
        serde_json::from_value(self.body.clone()).ok()
    }
}

impl EventMessage {
    /// Conversation id for message/conversation events (`…/conversations/{id}/…`).
    pub fn conversation_id(&self) -> Option<String> {
        let link = self.resource.get("conversationLink").and_then(Value::as_str).unwrap_or(&self.resource_link);
        let rest = link.split("/conversations/").nth(1)?;
        Some(rest.split('/').next()?.split(';').next()?.to_string())
    }
}

/// Who a connection registers as. The web client runs one socket per component, each with
/// its own `epid` and registration: chat (`TeamsCDLWebWorker`) and calling (`SkypeSpacesWeb`).
pub struct Client {
    /// `ua` in the connect URL's `tc` parameter.
    pub ua: &'static str,
    pub app_id: &'static str,
    pub template_key: &'static str,
    /// Builds the reply frame for a pushed request, given our `surl`.
    pub reply: fn(&str, &Value) -> Value,
}

pub const CHAT: Client = Client {
    ua: "TeamsCDL",
    app_id: "TeamsCDLWebWorker",
    template_key: "TeamsCDLWebWorker_2.7",
    reply: |_, req| ack(req),
};

/// Runs until the sign-in is revoked: connects, forwards events, reconnects with backoff.
/// `epid` identifies this client endpoint (also used by presence).
pub async fn run(session: Arc<Session>, epid: String, events: mpsc::UnboundedSender<Event>) {
    run_as(session, epid, &CHAT, events).await
}

/// [`run`] for another client component (see [`Client`]).
pub async fn run_as(session: Arc<Session>, epid: String, client: &Client, events: mpsc::UnboundedSender<Event>) {
    let mut backoff = Duration::from_secs(1);
    let mut con_num = 0u32;
    loop {
        let started = Instant::now();
        let reason = match connection(&session, &epid, con_num, client, &events).await {
            Ok(()) => "connection rotated".to_string(),
            Err(e) if e.needs_sign_in() => {
                log::warn!("trouter: sign-in no longer valid ({e}); stopping");
                let _ = events.send(Event::SignedOut(e.to_string()));
                return;
            }
            Err(e) => e.to_string(),
        };
        con_num += 1;
        if events.send(Event::Disconnected(reason.clone())).is_err() {
            return; // nobody listening any more
        }
        // A connection that lived a while resets the backoff.
        if started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_secs(1);
        }
        log::info!("trouter: disconnected ({reason}); reconnecting in {backoff:?}");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

async fn connection(session: &Session, epid: &str, con_num: u32, client: &Client, events: &mpsc::UnboundedSender<Event>) -> Result<()> {
    let t0 = Instant::now();
    let ms = || t0.elapsed().as_millis();
    let skype = session.skype_token().await?;
    log::info!(target: "join", "trouter {}: +{} ms skype token", client.ua, ms());
    let host = skype
        .gtms("calling_trouterUrl")
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| DEFAULT_TROUTER.trim_start_matches("https://").to_string());
    let registrar = skype.gtms("calling_registrarUrl").unwrap_or(DEFAULT_REGISTRAR).to_string();

    let tc = json!({"cv": "2026.37.01.1", "ua": client.ua, "hr": "", "v": CLIENT_VERSION}).to_string();
    let mut url = url::Url::parse(&format!("wss://{host}/v4/c")).unwrap();
    url.query_pairs_mut()
        .append_pair("tc", &tc)
        .append_pair("timeout", "40")
        .append_pair("epid", epid)
        .append_pair("cor_id", &uuid_v4())
        .append_pair("con_num", &format!("{}_{con_num}", now_ms()));
    let mut request = url.as_str().into_client_request().map_err(|e| Error::Other(e.to_string()))?;
    request.headers_mut().insert("Origin", "https://teams.microsoft.com".parse().unwrap());

    let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request))
        .await
        .map_err(|_| Error::Other("trouter connect: timed out".into()))?
        .map_err(|e| Error::Other(format!("trouter connect: {e}")))?;
    log::info!(target: "join", "trouter {}: +{} ms socket open", client.ua, ms());
    let (mut tx, mut rx) = ws.split();
    let opened = Instant::now();
    let mut last_frame = Instant::now();
    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;
    let mut seq = 0u32;
    let mut surl = String::new();
    let mut next_id = || {
        seq += 1;
        seq
    };

    loop {
        tokio::select! {
            frame = rx.next() => {
                let text = match frame {
                    Some(Ok(WsMessage::Text(t))) => t.to_string(),
                    Some(Ok(WsMessage::Close(_))) | None => return Err(Error::Other("socket closed".into())),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(Error::Other(format!("socket: {e}"))),
                };
                last_frame = Instant::now();
                match Frame::parse(&text) {
                    Frame::Connect => {
                        let token = session.access_token(auth::scope::IC3).await?;
                        let auth = json!({"name": "user.authenticate", "args": [{"headers": {
                            "X-Ms-Test-User": "False", "Authorization": format!("Bearer {token}"), "X-MS-Migration": "True"}}]});
                        send(&mut tx, format!("5:::{auth}")).await?;
                        log::info!(target: "join", "trouter {}: +{} ms authenticate sent", client.ua, ms());
                    }
                    Frame::Heartbeat => send(&mut tx, "2::".into()).await?,
                    Frame::Event { name, args } => match name.as_str() {
                        "trouter.connected" => {
                            surl = args.get(0).and_then(|a| a.get("surl")).and_then(Value::as_str)
                                .ok_or(Error::Other("trouter.connected without surl".into()))?.to_string();
                            log::info!(target: "join", "trouter {}: +{} ms trouter.connected", client.ua, ms());
                            register(session, &registrar, epid, &surl, client).await?;
                            log::info!(target: "join", "trouter {}: +{} ms registered", client.ua, ms());
                            let _ = events.send(Event::Connected { surl: surl.clone() });
                        }
                        "trouter.message_loss" => {
                            let ack = json!({"name": "trouter.processed_message_loss", "args": args});
                            send(&mut tx, format!("5:{}+::{ack}", next_id())).await?;
                            let _ = events.send(Event::MessageLoss);
                        }
                        other => log::debug!("trouter: event {other}"),
                    },
                    Frame::Request(req) => {
                        send(&mut tx, format!("3:::{}", (client.reply)(&surl, &req))).await?;
                        let path = req.get("url").and_then(Value::as_str).unwrap_or("").to_string();
                        let body = request_body(&req);
                        match serde_json::from_str::<Value>(&body) {
                            Ok(body) => { let _ = events.send(Event::Push(Push { path, body })); }
                            Err(e) => log::debug!("trouter: non-JSON push on {path} ({e})"),
                        }
                    }
                    Frame::Disconnect => return Err(Error::Other("server disconnect".into())),
                    Frame::Other => {}
                }
            }
            _ = ping.tick() => {
                if last_frame.elapsed() > SILENCE_TIMEOUT {
                    return Err(Error::Other("socket silent, assuming dead".into()));
                }
                if opened.elapsed() > MAX_CONNECTION_AGE {
                    let _ = tx.close().await;
                    return Ok(());
                }
                send(&mut tx, format!("5:{}+::{}", next_id(), json!({"name": "ping"}))).await?;
            }
        }
    }
}

async fn send<S>(tx: &mut S, text: String) -> Result<()>
where
    S: SinkExt<WsMessage> + Unpin,
    S::Error: std::fmt::Display,
{
    tx.send(WsMessage::text(text)).await.map_err(|e| Error::Other(format!("socket send: {e}")))
}

/// A request header, matched case-insensitively (services differ in casing).
pub fn header<'a>(req: &'a Value, name: &str) -> Option<&'a str> {
    let headers = req.get("headers")?.as_object()?;
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))?.1.as_str()
}

/// The request body as text. Calling services send large bodies as base64 of gzip
/// (zlib in older builds), flagged by `X-Microsoft-Skype-Content-Encoding: gzip`.
pub fn request_body(req: &Value) -> String {
    let body = req.get("body").and_then(Value::as_str).unwrap_or("");
    if header(req, "X-Microsoft-Skype-Content-Encoding") != Some("gzip") {
        return body.to_string();
    }
    inflate_base64(body).unwrap_or_else(|| {
        log::debug!("trouter: could not inflate a gzip body");
        String::new()
    })
}

/// base64 → gzip or zlib → UTF-8.
pub fn inflate_base64(b64: &str) -> Option<String> {
    use base64::Engine;
    use std::io::Read;
    let raw = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let mut out = String::new();
    if flate2::read::GzDecoder::new(&raw[..]).read_to_string(&mut out).is_ok() {
        return Some(out);
    }
    out.clear();
    flate2::read::ZlibDecoder::new(&raw[..]).read_to_string(&mut out).ok().map(|_| out)
}

/// Acknowledgement for a pushed request (echoes the correlation headers like the web client).
pub fn ack(req: &Value) -> Value {
    let header = |name: &str| req.get("headers").and_then(|h| h.get(name)).cloned().unwrap_or(Value::Null);
    let mut headers = serde_json::Map::new();
    for name in ["MS-CV", "trouter-request"] {
        if let v @ Value::String(_) = header(name) {
            headers.insert(name.into(), v);
        }
    }
    headers.insert("trouter-client".into(), json!(r#"{"cd":1}"#));
    json!({"id": req.get("id").cloned().unwrap_or(Value::Null), "status": 200, "headers": headers, "body": ""})
}

/// Tells the registrar to route our pushes (chat, presence... or incoming calls) to this socket.
async fn register(session: &Session, registrar: &str, epid: &str, surl: &str, client: &Client) -> Result<()> {
    let skype = session.skype_token().await?;
    let body = json!({
        "clientDescription": {
            "appId": client.app_id,
            "aesKey": "",
            "languageId": "en-US",
            "platform": "chrome",
            "templateKey": client.template_key,
            "platformUIVersion": CLIENT_VERSION,
        },
        "registrationId": epid,
        "nodeId": "",
        "transports": {"TROUTER": [{"context": "", "path": surl, "ttl": REGISTRATION_TTL_SECS}]},
    });
    let resp = session
        .http()
        .post(registrar)
        .header("X-Skypetoken", &skype.token)
        .header("x-ms-migration", "True")
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("registrar", status.as_u16(), resp.text().await?));
    }
    Ok(())
}

/// Removes a registration (`DELETE <registrar>/<epid>`), e.g. a short-lived calling socket's,
/// so the registrar stops routing pushes to it before its TTL runs out.
pub async fn unregister(session: &Session, epid: &str) -> Result<()> {
    let skype = session.skype_token().await?;
    let registrar = skype.gtms("calling_registrarUrl").unwrap_or(DEFAULT_REGISTRAR);
    let resp = session
        .http()
        .delete(format!("{registrar}/{epid}"))
        .header("X-Skypetoken", &skype.token)
        .header("x-ms-migration", "True")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("registrar delete", status.as_u16(), resp.text().await?));
    }
    Ok(())
}

/// socket.io 0.9 frames: `type:id:endpoint:data`.
#[derive(Debug, PartialEq)]
enum Frame {
    Disconnect,
    Connect,
    Heartbeat,
    Request(Value),
    Event { name: String, args: Value },
    Other,
}

impl Frame {
    fn parse(text: &str) -> Frame {
        let mut parts = text.splitn(4, ':');
        let kind = parts.next().unwrap_or("");
        let data = parts.nth(2).unwrap_or("");
        match kind {
            "0" => Frame::Disconnect,
            "1" => Frame::Connect,
            "2" => Frame::Heartbeat,
            "3" => serde_json::from_str(data).map(Frame::Request).unwrap_or(Frame::Other),
            "5" => match serde_json::from_str::<Value>(data) {
                Ok(v) => Frame::Event {
                    name: v.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                    args: v.get("args").cloned().unwrap_or(Value::Array(vec![])),
                },
                Err(_) => Frame::Other,
            },
            _ => Frame::Other,
        }
    }
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Random RFC 4122 v4 UUID (endpoint and correlation ids).
pub fn uuid_v4() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frames() {
        assert_eq!(Frame::parse("1::"), Frame::Connect);
        assert_eq!(Frame::parse("2::"), Frame::Heartbeat);
        assert_eq!(Frame::parse("0::"), Frame::Disconnect);
        assert_eq!(Frame::parse("6:::3+[\"pong\"]"), Frame::Other);
        let Frame::Event { name, args } = Frame::parse(r#"5:1::{"name":"trouter.connected","args":[{"surl":"https://x:3443/v4/f/a/"}]}"#) else {
            panic!()
        };
        assert_eq!(name, "trouter.connected");
        assert_eq!(args[0]["surl"], "https://x:3443/v4/f/a/");
        // Data may itself contain colons.
        let Frame::Request(r) = Frame::parse(r#"3:::{"id":7,"url":"/v4/f/a/messaging","body":"{\"a\":\"b:c\"}"}"#) else { panic!() };
        assert_eq!(r["id"], 7);
    }

    #[test]
    fn ack_echoes_correlation_headers() {
        let req = json!({"id": 1610120338, "headers": {"MS-CV": "abc", "trouter-request": "{\"id\":\"x\"}", "Host": "h"}});
        let a = ack(&req);
        assert_eq!(a["id"], 1610120338);
        assert_eq!(a["status"], 200);
        assert_eq!(a["headers"]["MS-CV"], "abc");
        assert!(a["headers"].get("Host").is_none());
    }

    #[test]
    fn inflates_gzip_bodies() {
        use base64::Engine;
        use std::io::Write;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(br#"{"callEnd":{"code":0}}"#).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(gz.finish().unwrap());
        // Header casing differs between CallController and ConversationService.
        let req = json!({"headers": {"x-microsoft-skype-content-encoding": "gzip"}, "body": b64});
        assert_eq!(request_body(&req), r#"{"callEnd":{"code":0}}"#);
        assert_eq!(request_body(&json!({"body": "{}"})), "{}");
        assert_eq!(header(&req, "X-Microsoft-Skype-Content-Encoding"), Some("gzip"));
    }

    #[test]
    fn push_conversation_id() {
        let body = r#"{"time":"t","type":"EventMessage","resourceType":"NewMessage",
            "resourceLink":"https://de.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19:abc@thread.v2/messages/123",
            "resource":{"id":"123","messagetype":"RichText/Html"}}"#;
        let p = Push { path: "/v4/f/x/messaging".into(), body: serde_json::from_str(body).unwrap() };
        assert!(!p.is_presence());
        let e = p.event().unwrap();
        assert_eq!(e.resource_type, "NewMessage");
        assert_eq!(e.conversation_id().as_deref(), Some("19:abc@thread.v2"));
        let channel = r#"{"resourceType":"NewMessage","resource":{"conversationLink":"https://x/v1/users/ME/conversations/19:c@thread.tacv2;messageid=1"}}"#;
        let e: EventMessage = serde_json::from_str(channel).unwrap();
        assert_eq!(e.conversation_id().as_deref(), Some("19:c@thread.tacv2"));
        assert!(Push { path: "/v4/f/x/unifiedPresenceService".into(), body: Value::Null }.is_presence());
    }

    #[test]
    fn uuid_format() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
    }
}
