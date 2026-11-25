# Calling and meetings: protocol notes (M8 recon)

Status (2026-11-04): **signaling verified on the wire** from Boss's four captures: HTTP requests (§5d–5f), Trouter callbacks (§4, §5g), our offer and the MP's answer (§7). The calling Trouter **registration** and **TRAP** come from the startup netlog (§4, §7 "ICE / TURN"). **M9: our own client signals a Meet now and the echo test call live** (§12). **M10: our media connects (ICE + DTLS-SRTP with str0m) and we appear in the roster; the echo bot's audio is received** (§13). **M12: screen sharing out** (§15). **Camera out** (§17). **Video in: remote shares (and cameras) received over MCP source requests** (§16). The MCP content is now known from our own data channel (§16). Sections still marked **[capture]** are static-only.

Wire sources (2026-11-04, gitignored `captures/`, Chrome "sanitized" HARs: `Authorization` and `Cookie` headers are stripped, `X-Skypetoken` is kept):
- `call-a-meetnow.har`: Meet now alone, mute/unmute, camera about 5 s, raise/lower hand, one reaction, leave.
- `call-b-testcall.har`: Settings → Make a test call (echo bot).
- `call-c-screenshare.har`: Meet now, share a window, then a screen, leave.
- `call-*-webrtc.txt`: `getUserMedia` only; `PeerConnections` is empty, so there is no remote SDP.
- None of the HARs has a websocket entry, a registrar POST or a TRAP request: each HAR starts at the Meet now / test call click, after the app had loaded.
- `call-d-netlog.json` (`chrome://net-export` with raw bytes): Meet now alone, camera on/off, mute, share a window, raise hand, reaction, leave. The Trouter websocket frames were decoded from the TLS plaintext. The sockets were already open when logging started, so there is still no registrar POST and no TRAP request.
- `startup-netlog.json` (`chrome://net-export` with raw bytes, Teams startup, no call): the registrar POSTs of the chat and calling Trouter sockets, the ECS `MDN_TRAP` config and the TRAP `GET /trap/tokens`.
- `call-d-rtcstats_dump.txt`: the PeerConnection config (`iceServers` without credentials), `createOffer`/`setLocalDescription` and the one `setRemoteDescription` (the answer after the client's `fromMsSdp`).

Static sources (2026-11-03):
- live `regionGtms` from authz (`probe gtms calling`), a read-only GET of `48:calllogs`
- the four HARs, which contain **no calling traffic at all**: no `conv`/`cc`/flightproxy/TRAP requests and no calling Trouter registration. Only the `calls-main-app` / `calling-app` UI bundles were loaded.
- the Teams v2 web calling stack, statically reverse engineered: chunk `calling-pluginless-<hash>.js` (about 3.2 MB) plus `cmd-trouter`, `services-calling-service-adapters` and `calling-pluginless-waimea-session`. They were fetched by chunk id from `runtime-<hash>.js` (see "How to refetch" at the end).

Line refs like `P:45306` point into `target/tmp/callrecon/pretty/pluginless.js` (js-beautify output, gitignored). They are only valid for build `runtime-7241ac84dada760f`.

Everything marked **[capture]** or **still open** must be confirmed before M9 code depends on it. Items marked confirmed or corrected were checked against the 2026-11-04 captures.

## 1. Big picture

- The web client uses **NGC signaling** (the Skype "next-gen calling" conversation service) over HTTPS, with **Trouter callbacks**, plus **standard browser WebRTC** for media:
  - unified plan, max-bundle, rtcp-mux, DTLS-SRTP, standard TURN
  - the SDP is rewritten into a Microsoft dialect before it goes on the wire.
- There is only **one configured HTTP entry point**: `calling_conversationServiceUrl` ("epconv"). Every later URL (`conversationController`, `links.*`, `callNotification.links.attach`, call-leg links) is a **link returned by the server**. The client never builds `*.cc.skype.com` URLs itself.
- **The server talks back by POSTing to callback URLs that the client puts in each request.** These are Trouter URLs: `<trouter surl>callAgent/<sessionId>/<8-hex causeId><suffix>`. Confirmed on the wire: `https://pub-ent-<region>-NN-f.trouter.teams.microsoft.com:3443/v4/f/<id>/callAgent/<session uuid>/<8 hex>/conversation/rosterUpdate/`, i.e. the same `surl` shape our chat Trouter gets. One session uuid per call; each link has its own 8-hex id.
- Media: the client offers SDP in the join POST (or in the epconv POST for a direct call); the answer arrives over Trouter **inside `callAcceptance.mediaContent`** (confirmed by capture d; for a meeting join there is no separate `mediaAnswer` callback). Screenshare and camera use **pre-negotiated** m-lines switched by `updateMediaDescriptions` (no new SDP, §5f).
- All requests go through the flightproxy (`https://api.flightproxy.teams.microsoft.com/api/v2/ep/<backend host>/…`), with `?i=<node>&e=<epoch>` routing query parameters that must be kept as returned.

## 2. Endpoints (regionGtms, EMEA tenant)

| Key | Value | Used by the web stack? |
|---|---|---|
| `calling_conversationServiceUrl` | `https://api-emea.flightproxy.teams.microsoft.com/api/v2/epconv` | **yes, seen**: the first POST of every call (201) |
| `calling_conversationServiceBaseUrl` | `https://api.flightproxy.teams.microsoft.com/api/v2/ep/api.conv.skype.com` | not seen |
| `calling_callControllerServiceUrl` | `https://emea.cc.skype.com` | no (cc URLs come back as links) |
| `calling_potentialCallRequestUrl` | `…flightproxy…/api/v2/ep/emea.cc.skype.com/cc/v1/potentialcall` | not in the pluginless stack |
| `calling_registrarUrl` | `https://teams.microsoft.com/registrar/prod/V2/registrations` | yes: Trouter registration (we already use it for chat) |
| `calling_trouterUrl` | `https://go-eu.trouter.teams.microsoft.com/v3/c` | yes: the Trouter socket (we use `/v4/c`) |
| `calling_keyDistributionUrl` | `https://api-emea.flightproxy.teams.microsoft.com/kd` | no: native SlimCore only (E2EE keys) |
| `calling_udpTransportUrl` | `udp://api-emea.flightproxy.teams.microsoft.com:3478` | no: native SlimCore only |
| `calling_callStoreUrl`, `calling_sharedLineOptionsUrl`, `calling_uploadLogRequestUrl` | `…flightproxy…/api/v2/ep/…` | log upload only |
| `callingS2S_*` (Broker, CallController, ConversationService, MediaController, PlatformMediaAgent, …) | `api.*.skype.com` | no: service-to-service |

- Backends seen behind the flightproxy (the cluster changes per call): `conv-<dc>-NN-prod-aks.conv.skype.com/conv/<convId>` (conversation), `cc-<dc>-NN-prod-aks.cc.skype.com/cc/v1/{callHub,active,mcProxy}/<callId>/…` (call controller), `broker-<dc>-NN-prod-aks.broker.skype.com/api/v1/{subscribe,publish}/<uuid>` (broker). `<dc>` was `frce`, `euno` and `swce` for a Paris user.
- The TURN credential endpoint (TRAP) is **not** in `regionGtms`. **Answered by the startup netlog:** it comes from the ECS config (`GET https://config.teams.microsoft.com/config/v1/Skype/1415_1.0.0.0?tenantId=…&aadUserId=…&userId=…`, key `MDN_TRAP`): `Service{url:"https://teams.cloud.microsoft/trap", tokenUrl:"https://teams.cloud.microsoft/trap/tokens", supportedTokenTypes:"skype AAD CAE"}`, `Relay.Turn{fqdns:["gateway-eu.az.relay.teams.cloud.microsoft"], realm:"rtcmedia", udpPort:3478, tcpPort:443, tlsPort:443}`, `Token{earlyRefreshMinutes:9720, earlyRefreshPercentage:4}`, `Http{connectionTimeout:30, requestTimeout:60}`. See §7 "ICE / TURN".
- Call history: chat service `GET /v1/users/ME/conversations/48:calllogs/messages?view=msnp24Equivalent&pageSize=N` (verified live, see §8).

## 3. Headers and auth (P:38072–38135)

```
X-Microsoft-Skype-Chain-ID:   <callId uuid>        (correlation id; the server may replace it)
X-Microsoft-Skype-Message-ID: <8-hex causeId><rest of a fresh uuid>
X-Microsoft-Skype-Client:     <clientName>/<platformId>/<uiBuildVersion>/os=..;osVer=..;deviceType=..;browser=..;browserVer=..;experienceName=../TsCallingVersion=<v>/Ovb=<v>   (real value below)
X-MS-Migration: True
Authorization: Bearer <AAD token, audience https://ic3.teams.office.com>   or   X-Skypetoken: <skypetoken>
MS-Teams-Ring / MS-Teams-Region / MS-Teams-Partition   (optional)
Content-Type: application/json
```

- **Token negotiation:** the first request advertises what the client supports. On a 401, the client reads `WWW-Authenticate: … token_types="skype aad cae"` and retries with an allowed type.
- **Confirmed (captures a–c): the web client sends `X-Skypetoken` (the authz skypetoken, `scp` 780) on every epconv, conv, cc and broker request, and never got a 401.** The sanitized HAR would hide a Bearer header, but the skypetoken alone being present and accepted is enough for us. No `MS-Teams-Ring`/`Region`/`Partition` negotiation either: they are always sent.

Headers seen on every calling request (values redacted where personal):
```
X-Skypetoken: <skypetoken>
X-Microsoft-Skype-Client: SkypeSpaces/1415/26101515216/os=macos; osVer=10.15.7; deviceType=computer; browser=chrome; browserVer=156.0.0.0/TsCallingVersion=2026.40.01.8/Ovb=<40-hex build hash>
X-Microsoft-Skype-Chain-ID: <uuid, one per call, same on every request of the call>
X-Microsoft-Skype-Message-ID: <fresh uuid per request>   (on a meeting's epconv POST its first 8 hex = debugContent.causeId)
X-MS-Migration: True
MS-Teams-Ring: general   MS-Teams-Region: de   MS-Teams-Partition: de01
Content-Type: application/json
```
- `SkypeSpaces/1415/<uiBuildVersion>` is the same client version the chat service already sees from us. The server echoes the client string back in `X-MS-Client-Version`.
- epconv response headers worth reading: `Location` (= `conversationController`), `X-Microsoft-Skype-Conversation-Type` (`AdHocMeeting` for the test call, `ScheduledMeeting` for Meet now), `X-Microsoft-Skype-Proxy-Cluster-Context` (the cc cluster), `X-Microsoft-Skype-Compression: gzip`. Content type `application/vnd.skype.gvc.v1.0+json`.

## 4. Trouter for calling

- The socket and registrar are the ones we already run for chat (`crates/teams-core/src/trouter.rs`, `docs/protocol.md` "Real-time"). The registrar body has the same shape: `clientDescription{appId, templateKey, platform, languageId, aesKey:"", platformUIVersion, productContext?}`, `registrationId`, `transports.TROUTER[{context, path:surl, ttl}]`. Unregister with `DELETE <registrar>/<registrationId>`.
- **Calling registration (startup netlog, confirmed):** the calling socket connects with `tc={"cv":"2026.40.01.1","ua":"SkypeSpaces","hr":"","v":"1415/26101515216"}` (the chat one with `"ua":"TeamsCDL"`), each with its own `epid` (= `registrationId`). About 0.2 s after `trouter.connected` it POSTs `https://teams.cloud.microsoft/registrar/prod/V2/registrations` (Bearer ic3 token; we use `X-Skypetoken`, accepted) → 202:
  ```
  {"clientDescription":{"appId":"SkypeSpacesWeb","aesKey":"","languageId":"en-US","platform":"chrome",
     "templateKey":"SkypeSpacesWeb_2.6","platformUIVersion":"1415/26101515216"},
   "registrationId":"<calling epid>","nodeId":"",
   "transports":{"TROUTER":[{"context":"","path":"<calling surl>","ttl":3600}]}}
  ```
  The chat registration is the same with `TeamsCDLWebWorker` / `TeamsCDLWebWorker_2.7`. `context` is empty for both. Only these two registrations happen at startup. Without the calling one, incoming-call pushes (eventId 107) will not reach us. `crates/teams-core/src/calling.rs` `TROUTER` uses these values (verified live, §12).
- **Corrected by capture d: the web client runs a second, calling-only Trouter connection.** The tab had three Trouter sockets:
  - `wss://pub-ent-<dc>-NN-t…/v4/c?…`, the chat one: `…/messaging` and `…/unifiedPresenceService` pushes.
  - `wss://go-eu.trouter.teams.microsoft.com/v4/c?…&dom=teams.cloud.microsoft`, the calling one: every `callAgent/…` callback and the root-path `evt` pushes.
  - `…&dom=outlook.office.com`, the calendar one: `…/calendar` pushes.
  So each client component has its own `epid`/`surl` and registration. The callbacks are path-routed: `<surl>callAgent/…` lands on the socket that owns `<surl>`. So our single chat socket should receive them if we put **its** surl in the links. That is an inference; the separate socket is the web client's design, not a proven requirement. Incoming-call `evt` pushes need the calling registration.
- **Callback requests (seen):** `3:::{"id":<int>,"method":"POST","url":"/v4/f/<id>/callAgent/<session>/<8hex>/<kind>/","headers":{…},"body":"<string>"}`.
  - Headers: `User-Agent: CallController/2.47.…` (call leg) or `ConversationService/1.11.…` (conversation), `X-Microsoft-Skype-Chain-ID` (our call's chain id), `X-Microsoft-Skype-Message-ID`, `X-Microsoft-Skype-Original-Message-ID`, `X-Microsoft-Skype-Tenant-Id`, `Trouter-Timeout`, `MS-CV`, `trouter-request`.
  - Large bodies (`call/acceptance`, `conversationUpdate`, `rosterUpdate`) carry `X-Microsoft-Skype-Content-Encoding: gzip`, and the body is base64 of **gzip** (the static notes said zlib; `zlib.decompress(b, 47)` handles both).
  - **Reply** on the same socket: `3:::{"id":<same>,"status":200,"headers":{"MS-CV":"<theirs>.0","trouter-request":<echoed>,"trouter-client":"{\"cd\":N}"},"body":""}`. For `call/acceptance` the reply also carries `X-Microsoft-Skype-Chain-ID`/`Message-ID` and the **acknowledgement as its body** (§5g). A `call/end` that arrives after we left was answered `404`.
- **Root-path pushes (seen):** `POST /v4/f/<id>/` from `Skype-NotificationHub/…`, `Content-Type: text/xml`, but with a JSON body `{"evt":115|116,"cp":"<base64 gzip JSON>"}`. 115 (`ACTIVE_CALL_STARTED`) came 1 s after the join and 116 (`NO_ACTIVE_CALLS`) right after leave. The inflated payload is `{correlationId:<chain id>, conversationController, userJoinTime, groupContext{threadId, messageId}, meetingInfo{organizerId, tenantId}}`. This is how other endpoints of the same user learn "you are in a call" (the official "Join on this device" banner).
- **Broker `subscribe` is not the callback channel** (confirmed by capture d, where the callbacks arrived over Trouter). Every call has a broker long-poll: `GET links.subscribe` (`…broker.skype.com/api/v1/subscribe/<uuid>/0`), started right after the epconv 201. The server holds it about 20 s and answers `202 {"message":"","nextSubscribeUrl":<same url>,"expirationTimeInSec":30}`. The client re-polls immediately and aborts the poll at leave (status 0 in the HAR). In all three captures every `message` was empty, while the call clearly received its answer and `callAcceptance` (cc links were used), so those came over Trouter. The broker most likely carries meeting pub/sub content (`brokerPublish` exists too). We should keep the poll alive like the web client does, in case the server expects it.
- The calling stack registers no path listener. It uses Trouter's catch-all handler:
  - A request whose URL contains `/callAgent/<sessionId>/` is routed to that call's signaling session.
  - Anything else is checked against the incoming-call `eventId`s.
  - The reply goes back on the same Trouter request id (`{status, headers?, body?}`). A 504 is sent automatically after 5 s.
- If the header `X-Microsoft-Skype-Content-Encoding: gzip` is present, the request body is base64 → zlib-inflate → JSON.
- Dispatch inside a call (P:43149):
  1. By top-level body key: `callNotification, mediaAnswer, mediaAcknowledgement, callAcceptance, callEnd, callProgress, callAcceptanceAcknowledgement, mediaNegotiation, mediaNegotiationFailure, holdCompletion, resumeCompletion, transfer…`.
  2. Then by URL suffix.
  3. De-duplication uses `X-Microsoft-Skype-(Original-)Message-ID`.

Callback suffixes (appended to `<surl>callAgent/<sessionId>/<causeId>`):
- Call leg: `/call/{progress,mediaAnswer,acceptance,redirection,end,mediaAcknowledgement,rejection,acknowledgement,mediaRenegotiation,replacement,newMediaOffer,balanceUpdate,controlVideoStreaming,dominantSpeakerInfo,csrcInfo,retargetCompletion,transfer,transferAcceptance,transferCompletion,holdCompletion,resumeCompletion,updateMediaDescriptions,monitorCompletion,updateCallStateCompletion}/`
- Conversation: `/conversation/{conversationEnd,conversationUpdate,localParticipantUpdate,rosterUpdate,addParticipantSuccess,addParticipantFailure,admitParticipantSuccess,admitParticipantFailure,admitAllStatus,removeParticipantSuccess,removeParticipantFailure,addModalitySuccess,addModalityFailure,contentSharingUpdate,contentSharingEnd,confirmUnmute,unmuteSuccess,unmuteFailure,muteUnmuteAsync,receiveMessage,sendMessageStatus,…}/`. There are also `/join/…` and `/subscribe/…` variants of `conversationEnd`.

Incoming-call event ids (P:30861):

| eventId | Meaning |
|---|---|
| 107 | NGC call (1:1) |
| 109 | GVC (group video call) |
| 111 | PSTN |
| 119 | screenshare + chat |
| 125 | call-queue supervisor |
| 126 | TFL/TFW |
| 128 | `MEETING_STARTED_NOTIFICATION` (proxied) |
| 115 | `ACTIVE_CALL_STARTED` (proxied) |
| 116 | `NO_ACTIVE_CALLS` (proxied) |
| 129 | `CALL_UPDATE_NOTIFICATION` (proxied) |

## 5. Sequences

### 5a. Meet now / start a call (client is the offerer)
```
client                                   epconv (flightproxy)          Trouter (our socket)
  | create RTCPeerConnection, gather ICE (no trickle: wait for gathering;
  |   meetings stop after the first host candidate)
  |-- POST calling_conversationServiceUrl  (create body §6a, SDP offer) -->|
  |<-- 200/201 {conversationController, links{leave,mute,admit,...}, roster, selfParticipant}
  |                                         server → POST <cb>/call/mediaAnswer/ ------>|
  |<---------------------------------------------- {mediaAnswer{mediaContent(SDP answer), links.mediaAcknowledgement}}
  |-- POST mediaAnswer.links.mediaAcknowledgement  (body: null)
  |                                         server → POST <cb>/call/acceptance/ ------->|
  |<---------------------------------------------- {callAcceptance{mediaContent, controllerName, callKeepAliveInterval, links{callLeg,hold,mediaRenegotiation,updateMediaDescriptions,...}}}
  |-- POST callAcceptance.links.acknowledgement  {callAcceptanceAcknowledgement{links{...cbs}}}
  |   (controllerName == "lobby" → we are waiting in the lobby; admission shows up as a roster/acceptance change)
  |<-- rosterUpdate / conversationUpdate pushes (<cb>/conversation/...)
  |-- every 0.9*callKeepAliveInterval s: POST links.callLeg {callParticipantUpdate:{}}
  |-- every ~2700 s (and whenever the Trouter surl changes): POST links.notificationLinks {participants{from}, roster, links{all conversation cbs}}
  |-- hang up: POST links.leave {participants{from}, conversationTransactionEnd{code:0}, callTransactionEnd{code:0}}
```
- **Join an existing conversation** (scheduled meeting, ongoing call): POST the *join* body (§6b) to the conversation URL instead of epconv.
- A `callEnd{code:409, conversationUrl.Location}` makes the client rejoin at `Location`. This is how "start a call on a thread that already has one" becomes a join.
- **Corrected by the captures:** a meeting is joined in two steps. First epconv creates (or finds) the meeting conversation from the meeting thread, **with no `callInvitation`**; then the client POSTs the join body with the SDP offer to the returned `conversationController` (§5d).
- **Corrected by capture d:**
  - There is no `call/mediaAnswer/` callback for a meeting join. The SDP answer comes in `call/acceptance/` (about 0.9 s after the join POST), with `mediaContent.fromMixer:true` and `skipIceReinvite:true`.
  - The client does **not** POST `links.acknowledgement`. It returns `{"callAcceptanceAcknowledgement":{"links":{…}}}` as the **Trouter reply body** to the acceptance request (§5g).
  - `callKeepAliveInterval` is **2700 s**, so the `callLeg` keepalive (every 0.9 × 2700 s) never showed up in calls of under 80 s.

### 5b. Incoming 1:1 call (client is the answerer)
```
Trouter push {evt:107, gp: base64(JSON) | cp: base64(deflate(JSON))}   (seen for evt 115/116: cp is base64 gzip, POSTed to the surl root)
  → {callNotification{from, to.participantId, links.attach, mediaContent?(SDP offer)},
     conversationInvitation{conversationController, isMultiParty, subject}, debugContent{callId, participantId}}
client: POST callNotification.links.attach  {attach{requireMediaContent, links.end}, endpointCapabilities,
         additionalActions:[{name:"join", url:<conversationController>, waitForResponse:true, input:<join body>}]}
  ← {callInvitation{mediaContent(offer), callModalities, links{mediaAnswer,acceptance,callLeg,progress,...}}, additionalActionResponses[0].output (= conversation response)}
(optional) POST links.progress {callProgress{status:"ringing"}}
accept:  POST links.acceptance {callAcceptance{acceptedBy, acceptedCallModalities, mediaContent(SDP answer), links{...cbs}}}
reject:  DELETE callInvitation.links.callLeg {callEnd{code:603, subCode, phrase}}
```

### 5c. Screenshare (P:55777)
Screenshare adds an `m=video` with `a=label:applicationsharing-video` to the same PeerConnection, and `"ScreenSharer"` to `callModalities`. There are two paths:
1. **Renegotiation:** POST `links.mediaRenegotiation` `{mediaNegotiation{callModalities, sender, links{mediaAnswer,rejection}, mediaContent(new offer)}}`. The answer arrives at `/call/mediaAnswer/`; the client sends an ack.
2. **Reinviteless**, when the server pre-negotiated sharing lines (`maxReinvitelessMediaForVBSSForWeb`): POST `links.updateMediaDescriptions` `{UpdateMediaDescriptions{mediaDescriptions{descriptions:[{mid, direction:"sendonly", subStreamIndex:0, label:"applicationsharing-video"}], negotiationTag, requestId}}}`.

**Confirmed: path 2 (reinviteless) in a meeting and in the test call.** No second SDP was sent. The offer already contains the sharing line (mid 11, `sendrecv`, `applicationsharing-video`), and sharing flips it to `sendonly` (§5f).

### 5d. Observed: Meet now (captures a and c, 2026-11-04)
Times are from the Meet now click (capture a: user paused in the pre-join screen for about 10 s).
```
 0.0 POST {middleTier}/beta/me/calendarEvents/privateMeeting/schedulingService/create        → 201
     {"meetingType":"MeetNow","isStreamEnabled":false,"subject":"<title>","unhideChatThread":true}
     ← {value:{subject, expiryTime(+60 d), groupContext{threadId:"19:meeting_<b64>@thread.v2"}, etag,
        meetingUrl:"https://api.scheduler.teams.microsoft.com/teams/<tid>/<oid>/19_meeting_…@thread.v2/0",
        links{join:"https://teams.microsoft.com/l/meetup-join/19%3ameeting_…%40thread.v2/0?context={Tid,Oid}",
              update, shortJoinUrl:"https://teams.microsoft.com/meet/<16-digit meetingCode>?p=<passcode>"},
        views{html}, teamsVtcTenantId, disableLobby:false}}
 0.1 GET chatsvc conversations/<thread>, threads?threadIds=<thread>, …/messages   (load the meeting chat)
     ── pre-join screen ──
10.5 POST epconv  (create, NO callInvitation)                                                → 201
     {conversationRequest{subject:null, roster{type:"Delta", rosterUpdate:<cb>}, properties{allowConversationWithoutHost:true,
        enableGroupCallEventMessages:true, enableGroupCallUpgradeMessage:false, enableGroupCallMeetupGeneration:false},
        links{conversationEnd, conversationUpdate, localParticipantUpdate, addParticipantSuccess, addParticipantFailure, receiveMessage}},
      groupContext:null, groupChat{threadId:<thread>, messageId:"0"}, participants{from}, capabilities:null,
      endpointCapabilities:73463, clientEndpointCapabilities:114259690, endpointMetadata{holographicCapabilities:3},
      meetingInfo{tenantId, organizerId}, endpointState{endpointStateSequenceNumber:0, endpointProperties{additionalEndpointProperties{infoShownInReportMode:"FullInformation"}}},
      debugContent{ecsEtag, causeId:<8 hex>}}
     ← conversation (§6c) with state.conversationType "scheduledMeeting", isMeetingActivated:false, links (incl. subscribe), meetingDetails, callLimits
10.9 GET links.subscribe (broker long-poll, repeats every ~20 s until leave)                 → 202
11.6 POST conversationController  (join body §6b + callInvitation with the SDP offer)        → 200
     ← conversation: roster{participants:{}, participantCounts}, activeModalities.call.links.participants
        (= https://cc-…/cc/v1/callHub/<callId>/1/k1/3/participantLegs), isMeetingActivated:true, selfParticipant{enableCaptcha, enforceConsentToJoin}
     ── server → Trouter: mediaAnswer / callAcceptance (not captured) ──
17.2 PUT chatsvc threads/<thread>/properties?name=topic   {"topic":"<title>"}
17.2 PUT chatsvc threads/<thread>/properties?name=meeting {"meeting":"<JSON string: id, subject, startTime=endTime=now,
        meetingType:"MeetNow", meetingJoinUrl, organizerId, tenantId, eventType:"Single", …>"}
17.3 POST links.updateEndpointState  {from, endpointState{endpointStateSequenceNumber:1, endpointProperties{preheatProperties:0}}}
17.6 PUT  {ups}/v1/me/endpoints/  {availability:"Busy", activity:"InACall", id:<endpointId>, activityReporting:"Transport", deviceType:"Web"}
17.8 PUT chatsvc users/ME/conversations/<thread>/properties?name=alerts {"alerts":"true"}
18.0 PUT links.updateEndpointMetadata  {participants{from}, endpointMetadata{holographicCapabilities:3}}  → 200 + conversation
18.1 POST links.updateParticipantProperties {from{id,endpointId,participantId}, to:[{id:<me>, propertyBag{aiVoiceConsent{sequenceNumber:1, value{aiVoiceConsentValue:"1"}}}}],
        links{updateParticipantPropertiesStatus:<cb>/conversation/updateParticipantPropertiesStatus/}, operationId:<uuid>} → 202
 …   in-call operations (§5f)
59.3 PUT {ups}/v1/me/endpoints/ {availability:"Available", activity:"Available", …}
59.4 POST links.leave (§6e)                                                                   → 204
```
- The meeting chat thread and the join links come from the **middle tier `schedulingService/create`**, not from epconv. The join body carries `meetingData{meetingCode, passcode}`, taken from `shortJoinUrl` (`/meet/<meetingCode>?p=<passcode>`).
- In capture c the client joined directly (no pre-join pause): create at 0.0 s, epconv at 0.8 s, join at 1.2 s.
- `participantId` changes per call and `endpointId` stays the same across calls, as expected. The epconv `causeId` and the join `mediaLegId` (32 uppercase hex) are fresh per call.

### 5e. Observed: test call (capture b)
```
 0.0 POST epconv  (create WITH callInvitation + SDP, conversationRequest.scenario:"UserInitiatedTestCall",
                   participants.to:[], groupChat:null, meetingInfo:null)                       → 201 (conversationType "adHocMeeting", isHostless)
 0.4 GET links.subscribe (broker long-poll)                                                   → 202
 1.0 POST links.addParticipantAndModality (= <conversationController>/add)                     → 202
     {disableUnmute:false, participants{from, to:[{id:"28:<echo bot app id>", participantId:<new uuid>}]},
      participantInvitationData:{}, replacementDetails:null, groupContext:null,
      groupChat{threadId:"19:<my oid>_<bot app id>@unq.gbl.spaces", messageId:null},
      links{addParticipantSuccess:<cb>, addParticipantFailure:<cb>}}
 1.0 PUT links.updateEndpointMetadata                                                          → 200
 1.1 POST cc mcProxy …/applyChannelParameters (§5f)                                             → 202
23.8 updateParticipantProperties screenSharerAttributes + updateMediaDescriptions mid 11 sendonly (a share was started during the test call)
25.0 POST links.leave                                                                          → 204
```
- So **"call someone" = epconv with the offer, then `/add` the callee**. The echo bot is an ordinary `28:` bot participant on a 1:1 `@unq.gbl.spaces` thread. A real 1:1 call probably has the same shape with an `8:orgid:` target, **not verified**.

### 5f. Observed in-call operations (all on server links, all with the headers in §3)
| Operation | Request | Body (observed) | Status |
|---|---|---|---|
| Mute / unmute | POST `links.updateEndpointState` | `{from, endpointState{endpointStateSequenceNumber:++n, endpointProperties{preheatProperties:0}, state{isMuted:true\|false}}}` | 200, empty |
| Camera on | POST cc `…/mcProxy/<callId>/13/k27/574/applyChannelParameters` then POST cc `…/active/<callId>/13/a3/764/updateMediaDescriptions` | `{applyChannelParameters{multiChannelParameter{mids:["1"], mediaParameter:"{\"maxVideoSendCapabilities\":{\"caps\":{\"max-width\":1280,\"max-height\":1280,\"max-fps\":30,\"max-streams\":3,\"max-layers\":3,\"sequence-number\":n}}}"}}}` then `{UpdateMediaDescriptions{mediaDescriptions{descriptions:[{mid:"1",direction:"sendrecv",label:"main-video"},{mid:"2"…"6",direction:"recvonly"},{mid:"11",direction:"recvonly"}], negotiationTag:"<participantId>;v_1", requestId:++n}}}` | 202 / 200 |
| Camera off | `updateMediaDescriptions` | same list with mid 1 `recvonly` (no label), same `negotiationTag` | 200 `{code:0, subCode:0, phrase:"Success.", resultCategories:["Success"], …}` |
| Start share | POST `links.updateParticipantProperties`, then `updateMediaDescriptions` | `to:[{id:<me>, propertyBag{screenSharerAttributes{sequenceNumber:1, value{source:1}}}}]`; then the list with `{mid:"11", direction:"sendonly", label:"applicationsharing-video"}`, `negotiationTag:"<participantId>;ss_N"` (N counts shares) | 202 / 200 |
| Stop share | `updateMediaDescriptions` | mid 11 back to `recvonly`, same `ss_N` tag | 200 |
| Presence while sharing | PUT `{ups}/v1/me/endpoints/` | `DoNotDisturb`/`Presenting` at share start, `Busy`/`InACall` at stop | 200 |
| Raise hand | POST `links.publishState` | `{from, publishedState{content{skinTone:0}, level:"user", stateType:"raiseHands", sequenceNumber:1}}` ← `{publishStateResponse{typeRank, stateId}}` | 200 |
| Lower hand | POST `links.removeState` | `{from, sequenceNumber:2, scope:"specified", stateIds:[<stateId>]}` ← `{removeStateResponse{results:[{stateId, result{code:0, subCode:5999, …}}]}}` | 200 |
| Reaction | POST `links.sendMessage` | `{from, messageContent:[{operationId, payload{values:[{id:<uuid>, name:"applause", count:1, attributes{skinTone:0}}]}, scope:"all", to:[], type:"Reaction"}]}` | 202 |
| Leave | POST `links.leave` | `{participants{from}, conversationTransactionEnd{reason:"noError", code:0, phrase:"ConversationEndNoModalityConnected"}, callTransactionEnd{code:0, subCode:0, phrase:"CallEndReasonLocalUserInitiated", resultCategories:["Success"]}}` | 204 |
- The cc `mcProxy` and `active` URLs appear in **no HTTP response**: they come from the `callAcceptance` callback (confirmed in capture d: `links.applyChannelParameters`, `links.updateMediaDescriptions`, §5g).
- The camera and share toggles never send SDP: the receive-side lines 2–6 (and 7–10) were negotiated up front.

### 5g. Observed with Trouter: Meet now (capture d, netlog)
Times are from the MT `schedulingService/create`.
```
 0.00 POST MT schedulingService/create                                  → 201
 0.85 POST epconv (create, no SDP)                                      → 201
 1.33 GET  broker subscribe (long-poll)                                 → 202 after ~20 s, repeated
 1.42 ⇐ Trouter conversation/conversationUpdate (×4 by 2.0 s)  conversation §6c, gzip
 1.49 POST conversationController (join + SDP offer)                    → 200
 2.40 ⇐ Trouter call/acceptance  (CallController, gzip):
        {callAcceptance{acceptedCallModalities:[], links{acknowledgement, callLeg, mediaRenegotiation, transfer,
            replacement, retargetCompletion, startOutgoingNegotiation, hold, monitor, updateCallState,
            controlVideoStreaming, applyChannelParameters, updateMediaDescriptions},
          mediaContent{contentType:"application/sdp-ngc-1.0", blob:<MS-SDP answer §7>, mediaLegId,
            escalationOccurring:false, newOffer:false, fromMixer:true, skipIceReinvite:true},
          callKeepAliveInterval:2700},
         debugContent{MPInstanceServiceUri:"https://<mp host>.mp.skype.com:10023/mediaprocessor/v1", MPInstanceId, MPPublicIpTagUsed:"Business", ProcessingCallControllerInstance}}
      ⇒ reply 200, body {callAcceptanceAcknowledgement{links{mediaRenegotiation, transfer, replacement, balanceUpdate,
            retargetCompletion, controlVideoStreaming, updateMediaDescriptions}}}   (all <cb>/call/… URLs)
 2.78 ⇐ conversationUpdate
 3.44 ⇐ conversation/rosterUpdate (gzip, §6d), then one per roster change (camera, mute, share)
 3.51 ⇐ root evt 115 (ACTIVE_CALL_STARTED)
 3.81 ⇐ conversation/updateParticipantPropertiesStatus  {participantInfos:[{transactionEnd{code:0, subCode:5999, …}, participant{id, key:"aiVoiceConsent", sequenceNumber}}], operationId}
 4.56 POST cc applyChannelParameters + updateMediaDescriptions (camera on), …   (HTTP as in §5f)
36.31 ⇐ conversation/receiveMessage  {from{…}, type:"Reaction", payload{values:[{name:"applause", count:1, attributes{skinTone:"0"}}]}, operationId}  (our own reaction echoed)
41.94 POST links.leave                                                   → 204
42.00 ⇐ call/end {callEnd{reason:"noError", sender{…}, code:0, subCode:0, phrase:"CallEndReasonLocalUserInitiated"}}  ⇒ reply 404 (call already gone)
42.11 ⇐ root evt 116 (NO_ACTIVE_CALLS)
```
- Every callback carries our `X-Microsoft-Skype-Chain-ID`, so it can be matched to the call even before parsing the URL.
- `rosterUpdate` per endpoint: `call.mediaStreams:[{type:"audio"|"video"|"applicationsharing-video"|"data", label, sourceId, direction, serverMuted, notInDefaultRoutingGroup, mdRequestId?, ordinal?, subTypes:[]}]`, `serverMuteVersion`, `appliedInteractivityLevel:"interactive"`, `negotiationTag`. Endpoint keys: `endpointCapabilities` (579 as seen by the server), `clientEndpointCapabilities`, `participantId`, `clientVersion`, `endpointMetadata`, `languageId`, `callLinks{replacement}`, `endpointJoinTime`, `modalityJoined:"Call"`, `endpointMeetingRoles`, and `endpointState` after the first mute. Participant keys: `version`, `state:"active"`, `advancedMeetingRole`, `details{id, displayName, displayNameSource, propertyBag, participantType:"inTenant", tenantId, objectId, …}`, `role`, `meetingRole`, `meetingRoles`.
- **`sourceId` = the answer's `a=x-source-streamid`** (201 audio, 202 main video, 212 sharing, 213 data). A stream's `direction` flips when `updateMediaDescriptions` is applied (`mdRequestId` follows our `requestId`). This is how other clients learn that we started video or sharing.

## 6. Payload shapes

### 6a. Create (P:41033)
```jsonc
{ "conversationRequest": {
    "applicationType": "…", "suppressDialout": false, "subject": null,
    "roster": { "type": "Delta", "rosterUpdate": "<cb>/conversation/rosterUpdate/" },
    "properties": { "allowConversationWithoutHost": …, "enableGroupCallEventMessages": …, … },
    "links": { "conversationEnd","conversationUpdate","localParticipantUpdate","addParticipantSuccess",
               "addParticipantFailure","addModalitySuccess","addModalityFailure","confirmUnmute","receiveMessage" } },
  "participants": { "from": { "id":"8:orgid:<oid>","displayName","endpointId","participantId","languageId" },
                    "to": [ { "id":"8:orgid:<oid>" } ] },
  "endpointCapabilities": <int bitmask>, "clientEndpointCapabilities": <int|null>, "endpointMetadata": {…}|null,
  "groupChat": { "threadId":"19:…@thread.v2", "messageId":"<id>|null" } | null,
  "meetingInfo": { "tenantId","organizerId","meetingType"?,"replyChainMessageId"? } | null,
  "endpointState": {…}, "meetingPreferences": {…},
  "callInvitation": {
    "callModalities": ["Audio","Video"],            // Audio | Video | ScreenSharer | ScreenViewer
    "links": { "progress","mediaAnswer","acceptance","redirection","end" },   // all <cb>/call/…/
    "clientContentForMediaController": { "controlVideoStreaming","csrcInfo","dominantSpeakerInfo"? },
    "mediaContent": { "contentType": "application/sdp-ngc-1.0", "blob": "<MS-SDP offer, plain text>" } },
  "debugContent": { "ecsEtag": "…" } }
```
- `endpointId` is one UUID per app instance. `participantId` is a client-generated UUID per call (confirmed: new in every capture, and reused as the `negotiationTag` prefix). The cc `callId` comes from the server (it shows up first in the `callHub` link).
- **Observed values (captures a–c, web client, build 26101515216):**
  - `conversationRequest` has **no `applicationType`**. It has `conversationType:null`, `subject`, `suppressDialout:true`, `roster`, `properties` (four booleans, see §5d), `links`, and `scenario:"UserInitiatedTestCall"` for the test call only.
  - `endpointCapabilities: 73463` (0x11EF7), `clientEndpointCapabilities: 114259690` (0x6CF76EA). The same in all three calls, so copy them verbatim.
  - `endpointMetadata: {"holographicCapabilities":3}`, `capabilities:null`, `contentSharing:null`, `groupContext:null`.
  - `participantPropertyBag: {aiVoiceConsent:{value:{aiVoiceConsentValue:"1"}, sequenceNumber:0}}`.
  - `endpointState: {endpointStateSequenceNumber:0|1, endpointProperties:{preheatProperties:1 (join only), additionalEndpointProperties:{infoShownInReportMode:"FullInformation"}}}`.
  - `callInvitation`: `callModalities` `["Audio","ScreenViewer"]` (camera off) or `["Audio","Video","ScreenViewer"]`; `replaces/transferor/clientTransferContext/customContext: null`; `links{progress, mediaAnswer, acceptance, redirection, end}`; `clientContentForMediaController{controlVideoStreaming, csrcInfo}`; `pstnContent{emergencyCallCountry:"", platformName:<X-Microsoft-Skype-Client value>, publicApiCall:false}`; `emergencyContent/locationContent/networkContent/areaContent: null`; `voicemailSettings:{}`.
  - `callInvitation.mediaContent` = `{blob:<MS-SDP>, contentType:"application/sdp-ngc-1.0", clientLocation:"FR", mediaDescriptions{descriptions:[{mid, direction, label?}…], requestId:1}, applyChannelParameters{multiChannelParameter{mids:["*"], mediaParameter:"{\"sendSideBWSeed\":{\"seedValueBitsPerSec\":600000}}"}}, mediaLegId:<32 uppercase hex>}`.
  - `debugContent: {ecsEtag:"<ECS etag>", causeId?}`.

### 6b. Join (P:41234)
The same as create, but **without** `participants.to`, `broadcast` and `contentSharing`. `conversationRequest.links` holds only `conversationEnd, conversationUpdate, localParticipantUpdate, addParticipantSuccess, addParticipantFailure, receiveMessage`. Optional `participants.from.applyServerMute`.

**Corrected by the captures:** the two meeting POSTs swap these shapes.
- The meeting **epconv** POST is the light body above (six links, no `contentSharing`, no `participants.to`, no `callInvitation`), plus `groupChat{threadId, messageId:"0"}` and `meetingInfo{tenantId, organizerId}`.
- The **join** POST to `conversationController` is the full create shape: nine links, `contentSharing:null`, `participants.to:[]`, `callInvitation`, `meetingData{meetingCode, passcode}`, and `participantPropertyBag`.

### 6c. Conversation response / `conversationUpdate` push
`{conversationController, sequenceNumber, state, meetingInfo, selfParticipant, roster, links{leave, mute, unmute, admit, admitAll, removeParticipant, addModality, updateEndpointState, updateEndpointMetadata, publishState, removeState, updateMeetingSettings, notificationLinks, getAllParticipants, …}}`

Observed (epconv 201 and join 200):
- Top level: `conversationController, sequenceNumber, subject, activeModalities{call{links{participants}}, groupChat{threadId, messageId}, lobby, realTimeActivityFeed{links…}}, state{isMultiParty, groupCallInitiator, isHostless, conversationType, isBroadcast, isMeetingActivated}, links, meetingDetails{capabilities, meetingCapability{…80 policy flags…}, meetingType:"Adhoc", meetingLiveState, …}, meetingStates, tenantId, region, meetingInfo, meetingData, callLimits{remainingDurationInMinutes:60, maxAllowedParticipants:100}, conversationStartTime`. `roster` and `selfParticipant` come only on the join.
- `links`: `leave, addParticipant, removeParticipant, addModality, addParticipantAndModality (…/add), removeModality, mute, unmute, notificationLinks, merge, updateEndpointMetadata, updateEndpointState, admit, admitAll, subscribe, brokerPublish, brokerHttpTransport, conversationHttpTransport, setMeetingLayout, updateParticipantProperties, updateParticipantRole (join), reportSyntheticMedia, publishState, removeState, updateMeetingSettings, searchParticipants, getAllParticipants, updateMeetingGroups, updateParticipantMapping, joinMeetingGroup, leaveMeetingGroup, sendMessage, updateMeetingStates`.
- `brokerHttpTransport` / `conversationHttpTransport` are plain `http://<ip>/enc` URLs. The web client never called them.

### 6d. Roster (`/conversation/rosterUpdate/`)
```jsonc
{ "type":"Delta", "sequenceNumber":n, "participantCounts":{…},
  "participants": { "<mri>": { "details":{ "id","displayName","tenantId","participantType" }, "role","meetingRole",
      "endpoints": { "<endpointId>": { "participantId","endpointType","endpointState","publishedStates",
          "call": { "mediaStreams":[{ "type","label","sourceId","direction","serverMuted" }] },
          "lobby"?: {…} } } } } }
```
A participant whose endpoints have neither `call` nor `lobby` has left.

### 6e. In-call operations (all URLs are server links)

| Operation | Request | Body |
|---|---|---|
| Hang up | POST `links.leave` | `{participants{from}, conversationTransactionEnd{reason:"noError",code:0}, callTransactionEnd{code:0,subCode:0}}` |
| Cancel ringing | POST `links.leave` | same shape, code 487 |
| End for all | DELETE `conversationController` | same shape |
| Self mute | local track mute, then POST `links.updateEndpointState` | `{from, endpointState{…, state{isMuted:true}, endpointStateSequenceNumber:++n}}` (confirmed, §5f) |
| Unmute when server-muted | POST `links.unmute` | `{from, mediaTypes:["audio"]}` |
| Mute others | POST `links.mute` | `{from, scope:"all"\|"specified", muteParticipants:[{id}], mediaTypes:["audio"]}` |
| Admit | POST `links.admit` | `{participants{from, to:[{id,displayName}]}, links{admitSuccess,admitFailure}}` |
| Admit all | POST `links.admitAll` | `{participants{from}, links{admitAllStatus}, operationId}` |
| Hold / resume | POST `links.hold`, then the `resume` link | `{hold{holdType, links{holdCompletion}}}` / `{resume{links{resumeCompletion}}}` |
| Raise hand | POST `links.publishState` | `{from, publishedState{stateType:"raiseHands", level:"user", content{skinTone:0}, sequenceNumber}}` (confirmed, §5f) |
| Keepalive | POST `links.callLeg` | `{callParticipantUpdate:{}}` |

End codes: 0 success, 302 redirected, 408 timeout, 409 conflict (rejoin at `Location`), 487 cancel, 603 reject.

## 7. Media (browser path)

### SDP transport
- Plain-text SDP in `mediaContent.blob`, with `contentType "application/sdp-ngc-1.0"` (`sdp-ngc-0.5` is also accepted). No base64, no compression.
- **No trickle ICE.** The offer is sent once gathering is "done":
  - meetings: the first host candidate (`iceHostCandidateOnly`)
  - 1:1 calls: the first relay candidate
  - otherwise a 20 s timeout.
- **Confirmed:** all three offers (two meetings and the test call, which is an ad-hoc multiparty conversation) carry exactly **one** candidate: `a=candidate:<f> 1 udp 2122194687 <LAN IPv4> <port> typ host`, on the first m-line only. No srflx or relay candidate is sent, and there are no end-of-candidates lines. `a=ice-options:trickle` is still present, but no trickle request follows.

### Our offer on the wire (captures a–c, identical structure in all three)
Session: `v=0`, `o=- <id> 2 IN IP4 127.0.0.1`, `s=-`, **`b=CT:4000`**, `t=0 0`, `a=extmap-allow-mixed`, `a=msid-semantic: WMS *`, `a=group:BUNDLE 0 1 2 3 4 5 6 7 8 9 10 11 12`.

| mid | m-line | label | direction | x-ssrc-range | notes |
|---|---|---|---|---|---|
| 0 | `m=audio <port> RTP/SAVP 109 105 111 97 9 0 8 13 110 126` | main-audio | sendrecv | 1 SSRC | the only line with a candidate; `a=rtcp-fb:111 transport-cc` |
| 1 | `m=video <port> RTP/SAVP` 16 PTs | main-video | sendrecv | 100 SSRCs | our camera (simulcast range); without a track it has `a=ssrc:<x> fake_attribute:fake_value` |
| 2–6 | same as 1 | main-video | sendrecv in SDP | 1 + RTX (`ssrc-group:FID`) | receive slots for remote videos; `mediaDescriptions` marks them `recvonly` |
| 7–10 | `m=video` 24 PTs | main-video | recvonly | `1-1` | adds H.264 High 4:4:4 (`f4001f`, PT 41/43), PT 120 and AV1 profile 1 (PT 47); `a=ssrc:1 cname:<x>` |
| 11 | same as 1 | applicationsharing-video | sendrecv in SDP | 1 + RTX | screenshare, switched by `updateMediaDescriptions` |
| 12 | `m=x-data <port> RTP/SAVP 127 126` | data | sendrecv | 1 | `a=rtpmap:127 x-data/90000`, `a=rtpmap:126 rtx/90000`, `a=fmtp:126 apt=127`, `a=x-data-protocol:sctp`, `a=sctp-port:5000`, `a=max-message-size:262144` |

Per m-line, every line repeats: `c=IN IP4 <LAN ip>`, `a=rtcp:<port>`, `a=setup:actpass`, `a=mid`, `a=ice-ufrag`/`a=ice-pwd` (the same on every line), `a=fingerprint:sha-256 …` (the same on every line), `a=ice-options:trickle`, `a=rtcp-mux`, `a=label` and the `x-signaling-fb` line. Video adds `a=rtcp-rsize`. All lines use **one port** (bundle).
- **Audio PTs:** 109 `SATINFB/48000/2` (`fmtp decoderversion=1`), 105 `CN/48000`, 111 `opus/48000/2` (`minptime=10;useinbandfec=1`), 97 `RED/8000` (`fmtp 111/111`), 9 G722, 0 PCMU, 8 PCMA, 13 CN/8000, 110 `telephone-event/48000`, 126 `telephone-event/8000`. Audio extmaps: 1 ssrc-audio-level, 2 abs-send-time, 3 transport-cc, 4 sdes:mid.
- **Video PTs (lines 1–6, 11):** H.264 102 (`64001f`, pm 1, with `max-fs=8160;max-mbps=244800;max-fps=3000`), 104 (`42001f` pm 0), 108 (`42e01f` pm 1), 114 (`42e01f` pm 0), 116 (`4d001f` pm 1), 39 (`4d001f` pm 0), 118 (`64001f` pm 1), AV1 45 (`level-idx=5;profile=0;tier=0`), each with an RTX PT (`apt=`). All carry `level-asymmetry-allowed=1`. No VP8/VP9.
- **Video RTCP feedback:** `a=rtcp-fb:* goog-remb | transport-cc | ccm fir | nack | nack pli`.
- **Video extmaps:** toffset, abs-send-time, video-orientation, transport-cc, video-content-type, video-timing, color-space, sdes:mid, rtp-stream-id, repaired-rtp-stream-id, the AV1 dependency descriptor, and `video-layers-allocation00-non-advertised`.
- **Security:** DTLS only. There is no `a=crypto` anywhere, the proto is `RTP/SAVP` on every line (never `SAVPF`), and the fingerprint is SHA-256 with `setup:actpass`.
- **Not present:** `a=rid`, `a=simulcast`, `b=AS`, `x-mediabw`, `x-source`, `x-caps`, `x-candidate-ipv6`, `a=crypto`.
- The offer's `mediaContent.mediaDescriptions` lists the real intent per mid (`recvonly` for 1–6 and 11 when the camera is off, mid 1 `sendrecv` + `main-video` when it is on). The SDP direction is not the source of truth for the server.

### The MP's answer on the wire (capture d, `callAcceptance.mediaContent.blob`)
Session: `o=- <n> 0 IN IP4 127.0.0.1`, `s=session`, `c=IN IP4 <MP relay IPv4>`, **`b=CT:10000000`**, `a=group:BUNDLE 0 … 12` (all 13 mids accepted), `a=x-plaza-msi-range:1-100 101-200`, `a=x-mediabw:main-video send=8100;recv=8100`, `a=x-mediabw:applicationsharing-video send=8100;recv=8100`. **No `a=ice-lite`** (and none after the client's `fromMsSdp` either).

| mid | answer m-line | direction | MP stream ids |
|---|---|---|---|
| 0 | `m=audio 3480 RTP/SAVP 109 120 111 97 9 0 8 13 101` | (none = sendrecv) | `x-source-streamid:201`, `x-ssrc-range:1000-1000` |
| 1–6 | `m=video 3480 RTP/SAVP 107 99` | (none) | streamid 202–207, ranges 1001-1100 … 1501-1600, `ssrc-group:FID <base> <base+50>` |
| 7–10 | `m=video 3480 RTP/SAVP 107 99` | `sendonly` (MP → us) | streamid 208–211 |
| 11 | `m=video 3480 RTP/SAVP 107 116 99 112` | (none) | streamid 212, `applicationsharing-video` |
| 12 | `m=x-data 3480 RTP/SAVP 127 126` | (none) | streamid 213, `a=x-data-protocol:sctp`, `126 rtx apt=127;rtx-time=3000`; **no `a=sctp-port`** |

- **ICE:** the same `ice-ufrag`/`ice-pwd` on every line. Four candidates, on mid 0 only:
  ```
  a=candidate:1 1 UDP 54001663 <MP v4> 3480 typ relay raddr 10.x rport 3480 MTURNID <u64>
  a=candidate:3 1 tcp-pass 18087935 <MP v4> 3478 typ relay raddr 10.x rport 3478
  a=candidate:4 1 UDP 54001663 <MP v6> 3480 typ relay raddr fd00:… rport 3480 MTURNID <u64>
  a=candidate:5 1 tcp-pass 18087935 <MP v6> 3478 typ relay raddr fd00:… rport 3478
  ```
  The MP sits behind Microsoft "transport relay" addresses (`typ relay` + the non-standard `MTURNID`, and `tcp-pass` instead of `tcp … tcptype passive`). The browser sees them rewritten as standard `udp`/`tcp … tcptype passive`. So we must reach UDP 3480 or ICE-TCP (active, RFC 4571) on 3478 of the MP's public address, with our host candidate only. Our TURN relay is a fallback.
- **DTLS:** `a=setup:passive` on every line, so **we are the DTLS client**. The fingerprint is SHA-256 (the certificate type is still unknown until a handshake).
- **Payload types are the MP's own:**
  - Video uses PT 107 (H.264) + 99 (RTX), and 116 (AV1) + 112 (RTX) on the sharing line.
  - Audio has CN 120 and telephone-event 101.
  - **None of 107/99/116/112/120/101 is in our offer with that meaning** (in our offer 107 is an RTX PT). The answer is matched by codec name, not by PT, so our translator must remap PTs (str0m expects standard answers).
- **Video codec:** `fmtp:107 profile-level-id=42C01E;packetization-mode=1;max-mbps=108000;max-fs=3600;max-br=2000;max-fps=3000`, i.e. Constrained Baseline 3.0, up to 1280×720 (3600 MBs) at 30 fps (`max-fps` × 100) and 2 Mbit/s. `b=AS:2400` per video line. `fmtp:99 apt=107;rtx-time=3000`. Sharing AV1: `profile=0;level-idx=4;tier=0`. Video RTCP feedback: `a=rtcp-fb:* x-message app`, `nack`, `nack pli`, `goog-remb`, `ccm fir`, `transport-cc`.
- **Audio:** `SATINFB` first, then CN/48000 120, `OPUS/48000/2` (no fmtp), `RED/8000` (fmtp none), G722, PCMU, PCMA, CN/8000, `telephone-event/8000` 101 (`0-16`), `a=ptime:20`. The browser-side answer (rtcstats) shows `a=fmtp:111 usedtx=1` and `RED/48000/2`: those are added by the client's `fromMsSdp`, not sent by the MP.
- **Extmaps (video):** abs-send-time, transport-cc, sdes:mid, rtp-stream-id, repaired-rtp-stream-id, video-layers-allocation00-non-advertised (with `\` as in our offer). Audio: abs-send-time, transport-cc.
- **x-signaling-fb:** audio `send:dsh`; video `send:src,csrc,vc recv:src` (the mirror of ours).
- The client's `fromMsSdp` adds `a=rid:1..3 recv` + `a=simulcast:recv 1;2;3` on mid 1 (our simulcast send), rewrites the H.264 fmtp to `42C02A`, sets proto `UDP/TLS/RTP/SAVPF`, and turns `m=x-data` into `m=application … webrtc-datachannel` with `a=sctp-port:5000`.

Browser side (rtcstats, capture d):
- `RTCPeerConnection({iceServers:[{urls:["turn:gateway-eu.az.relay.teams.cloud.microsoft:3478?transport=udp", "turn:…:443?transport=tcp", "turns:…:443"]}], bundlePolicy:"max-bundle", encodedInsertableStreams:true})`. The credentials were stripped by rtcstats. `encodedInsertableStreams` confirms the encoded-streams path is live.
- One throwaway PC first (`createOffer` with offerToReceive*, then `close`): a capability probe.
- `createDataChannel("main-channel", {ordered:true})`, 1 audio + 11 video transceivers, `setLocalDescription` (offer), then exactly **one** `setRemoteDescription` (answer) for the whole call. Camera and screenshare caused no renegotiation.
- The browser did gather srflx, relay (via our TURN server), IPv6 and TCP-active candidates; none was signaled, and the offer kept only the first host candidate.

Still missing: the data-channel (MCP) payloads (inside DTLS, not in any capture). The TRAP request and the calling registrar POST are now known (§4, "ICE / TURN").

### MS-SDP dialect (`toMsSdp` P:70498, reversed by `fromMsSdp`)
- Every m-line is labelled `a=label:main-audio | main-video | applicationsharing-video | data`.
- The proto says **`RTP/SAVP` even with DTLS**. The fingerprint is moved into each m-line.
- `a=x-ssrc-range:<first>-<last>` is added: 1 SSRC, or 100 with simulcast. `a=rid` and `a=simulcast` are stripped before sending and rebuilt for the browser on receive.
- In extmap URIs, `/` is replaced by `\` (abs-send-time, transport-cc).
- `x-signaling-fb` attributes:
  - audio: `a=x-signaling-fb:* x-message app recv:dsh`
  - video: `a=x-signaling-fb:* x-message app send:src recv:src,vc`
- Session bandwidth: **corrected to `b=CT:4000`** on the wire (the bundle default 7000 is not what the client sends). Video RTCP feedback is collapsed to `a=rtcp-fb:* <fb>`; audio keeps `a=rtcp-fb:111 transport-cc`.
- The data channel goes out as `m=x-data <bundle port> RTP/SAVP 127 126`, `a=rtpmap:127 x-data/90000`, `a=x-data-protocol:sctp`, `a=label:data`, and comes back as `m=application … webrtc-datachannel`. **Corrected:** the offer itself already keeps `a=sctp-port:5000` and `a=max-message-size:262144`, and adds an RTX PT 126.
- **Corrected:** the video proto is `RTP/SAVP` like every other line, not `RTP/SAVPF` as in the bundle example below.
- Other MS attributes the parser knows: `x-mediabw`, `x-source`, `x-source-streamid`, `x-caps`, `x-mediasettings`, `x-candidate-ipv6`, `x-multi-stream`, `cryptoscale`.
- Example of the expected video line (from the bundle):
  ```
  m=video 3480 RTP/SAVPF 107 99
  a=rtpmap:107 H264/90000
  a=rtpmap:99 rtx/90000
  a=fmtp:107 max-fs=240;max-mbps=3600;max-br=208;max-fps=1500;profile-level-id=42C02A;packetization-mode=1
  a=fmtp:99 apt=107
  ```

### ICE / TURN
- The browser uses **standard TURN**, not MS-TURN. `msturn` relays exist only for the native stack.
- iceServers:
  ```
  turn:<ip>:<udpPort>?transport=udp
  turn:<ip>:<tcpPort>?transport=tcp
  turns:<fqdn>:<tlsPort>
  ```
  with `username`/`credential` from **TRAP**.
- TRAP is `GET <tokenUrl>` with `api-version: 2`, Bearer (AAD) or `X-Skypetoken`. **TURN servers confirmed (capture d):** `turn:gateway-eu.az.relay.teams.cloud.microsoft:3478?transport=udp`, `turn:…:443?transport=tcp`, `turns:…:443`.
- **TRAP confirmed (startup netlog, 1.6 s after the calling registration):** `GET https://teams.cloud.microsoft/trap/tokens` with headers `X-Skypetoken`, `api-version: 2`, `Accept: application/json, text/javascript` (no Bearer) → 200, `api-supported-versions: 1.0, 2.0`:
  ```
  {"tokens":[{"realm":"\"rtcmedia\"","username":"<base64, 56 chars>","password":"<base64, 28 chars>"}],"expires":604800}
  ```
  So the **TTL is 604800 s (7 days)**. Note the realm comes back with literal quotes (`"\"rtcmedia\""`), matching ECS `Relay.Turn.realm:"rtcmedia"`. ECS `Token.earlyRefreshMinutes: 9720` (6.75 days) means refreshing about 6 h before expiry. Since the offer carries only a host candidate, TURN only matters as a fallback: a relay candidate would reach the MP as peer-reflexive without signaling. That is an inference, not seen. Not yet called by us (M10).
- **Server ICE-lite: no** (capture d). The MP answer has no `a=ice-lite` and offers relay-type candidates on UDP 3480 / TCP 3478 (§7, "The MP's answer"). The alternative Waimea path (off by default) builds a remote SDP with `a=ice-lite`, TCP-passive server candidates and a non-standard `a=sctp-init`.

### Security
- **DTLS-SRTP** (confirmed: the MP answers `setup:passive`, so we are the DTLS client). SDES (`a=crypto`) is only a legacy MSRTC/SIP fallback.
- The `/kd` key distribution and E2EE exist only in the native/Electron stack. The web client doesn't do E2EE calls.

### Codecs
- **Audio:** Opus/48000/2; also CN/48000, G722, PCMU/PCMA, telephone-event. RED is renumbered to PT 97 and written as `RED/8000` on the MS side (confirmed).
  - **Corrected:** the offer's Opus fmtp is `minptime=10;useinbandfec=1`, with **no `usedtx`**. The forced `usedtx=1` is added locally to the MP's answer by `fromMsSdp` (capture d), so the static note was right about the effect but not about where it is applied.
  - **Corrected:** `SATINFB/48000/2` (PT 109, `decoderversion=1`) **is offered, and first**. So the encoded-streams/custom-codec path is live in this build. We should simply not offer it.
- **Video:** H.264 and **AV1 (corrected: offered on this build, PT 45 profile 0, and PT 47 profile 1 on the recv-only lines)**. No VP8/VP9 (confirmed).
  - Offered H.264 profiles: `64001f`, `42001f`, `42e01f`, `4d001f`, plus `f4001f` on the recv-only lines, each with packetization-mode 1 and 0. `42C02A` does not appear in the offer, so the send profile is decided after the answer. Still open.
  - The server states its receive limits in the fmtp: `max-fs`, `max-mbps`, `max-fps` (×100), `max-br`.
  - Resolution ladder from 320x180@7 to 1920x1080@30.
- **RTCP feedback:** goog-remb, transport-cc, ccm fir, nack, nack pli.
- **Header extensions** (whitelist): abs-send-time, transport-wide-cc-01, video-layers-allocation00, sdes:mid, sdes:rtp-stream-id, repaired-rtp-stream-id, AV1 dependency descriptor. **Corrected:** the offer also carries toffset, video-orientation, video-content-type, video-timing, color-space and ssrc-audio-level (see "Our offer on the wire"). The whitelist probably applies to the answer.
- **Screenshare (VBSS):** H.264 on its own `m=video`, captured at up to 1920x1080 @ 15 fps (confirmed: `getDisplayMedia` asks for `width.max 1920, height.max 1080, frameRate.ideal 15, resizeMode none`; the camera asks for exactly 1280x720 at 15–30 fps) (falls back to 7.5 / 3.75 / 1.87), `contentHint "text"`. Bandwidth ladder from 80 kbps to 3 Mbps.

### Data channel / MCP (media control plane)
- One SCTP channel labelled `"main-channel"`.
- 11-byte binary header:
  ```
  0x10|hdrLen>>8, hdrLen&0xff, start<<7|dataId, u16 seq, u8 remainingFragments, u32 sourceId, u8 nRecipients, u32 recipients[]
  ```
- MCP uses `dataId 18`, recipient `0xFFFFFFFC`, payload `0x01` + a JSON array.
- Handshake: `{type:"syn", client_capabilities:["dsh","bwe","sr","ssbwe","leave","vdclc","heartbeat"]}`.
- Message types include dominant-speaker history (`dsh`), `bwe`, `ControlVideoStreaming` and video-source subscription (`ApplyChannelParameters…`). The schemas are **[capture]**.

## 8. Call history: `48:calllogs` (verified live, read-only)
`GET {chatService}/v1/users/ME/conversations/48:calllogs/messages?view=msnp24Equivalent&pageSize=N` returns normal chat messages:
- `messagetype:"Text"`, `s2spartnername:"concore_gvc"`
- content: `"Call Logs for Call <callId>"`
- the record itself is a JSON **string** in `properties["call-log"]`:

```jsonc
{ "startTime":"…Z", "connectTime":"…Z", "endTime":"…Z",
  "callDirection":"incoming|outgoing", "callType":"twoParty|multiParty", "callState":"accepted|…",
  "userParticipantId":"<uuid>", "originator":"8:orgid:<oid>", "target":"8:orgid:<oid>|null",
  "originatorParticipant":{ "id","tenantId","type":"default","displayName","applicationType","alternateId" },
  "targetParticipant":{…}|null, "participants":["8:orgid:<oid>"]|null, "participantList":[{…}]|null,
  "callId":"<uuid>", "threadId":"19:…|null", "messageId":"0|null", "sessionType":"default",
  "sharedCorrelationId":"<uuid>", "callAttributes":null, "forwardingInfo":null, "transferInfo":null }
```
Only `accepted` calls were in the sample; the values for missed and declined calls are **[capture]**.

## 9. Rust media stack: recommendation

**str0m** (0.25, sans-IO) as the core, with **`turn-client-proto` + `turn-client-rustls`** for TURN. `webrtc-rs` (`rtc`/`webrtc` 0.21) is plan B. Reasons:
- **Sans-IO fits gpui:** we drive it from one network thread with no tokio coupling.
- **It covers what we need between VideoToolbox/libopus and the network:**
  - H.264 (STAP-A/FU-A) and Opus packetizers, NACK/RTX, pacer
  - TWCC bandwidth estimation (libwebrtc-aligned), REMB, PLI/FIR, simulcast, SCTP data channels
  - offerer and answerer roles plus renegotiation; unknown `a=x-*` lines parse without errors
  - a "Direct API" that bypasses SDP, useful because we translate MS-SDP anyway.
- **Its bundle-only, rtcp-mux-only model matches Teams exactly.** It has a CommonCrypto backend on macOS.
- **It runs in production:** Lookback, Firezone (its ICE agent `is`), and Parity's litep2p.
- **Against webrtc-rs:** the 2026 async rewrite is young, and its built-in TURN client does UDP only (no TCP/TLS). Its advantages are a freer SDP model, RSA in DTLS, and standalone SRTP/SDES.

Risks and gaps we must fill:
1. str0m's default DTLS (dimpl) has **no RSA**. If the Teams media processor (MP) uses an RSA certificate, switch to the `openssl` feature.
2. **A TURN client** over UDP 3478 and TCP/TLS 443 (Firezone's snownet is a reference).
3. Interface discovery and socket ownership; ICE-TCP active with RFC 4571 framing.
4. **An MS-SDP ↔ standard SDP translator** (str0m wants `a=mid` everywhere). Capture d adds three jobs for it: remap the MP's own payload types (matched by codec name), turn `tcp-pass` / `MTURNID` candidates into standard ones, and map `x-source-streamid` to roster `sourceId`.
5. An audio jitter buffer with packet-loss concealment.

M10 spike order:
1. DTLS against a real MP (certificate type, DTLS version, role).
2. ICE via TRAP TURN over UDP, then forced TCP/TLS 443.
3. Feed the captured MS-SDP answer (capture d, §7) into str0m through the translator. We are the DTLS client (`setup:passive` on the MP).
4. Bring up the data channel and MCP `syn`.
5. Opus both ways; H.264 send and receive, including screenshare.
6. Measure CPU and latency on macOS.

**Library risks, as verified in M10 (§13):**
- **DTLS certificate type: ECDSA, verified.** dimpl (str0m's default DTLS, on the `aws-lc-rs` backend we use) has no RSA, and it completed the handshake with three different MPs. So the MP's certificate is ECDSA and we do not need the `openssl` feature. The MP negotiated DTLS 1.2.
- **ICE-TCP active (RFC 4571), str0m #699** ("Incoming DTLS data is not being consumed", OpenSSL backend): not exercised; UDP to the MP worked on the first try every time.
- **SSRCs not tied to a stream (#1090):** we declare the audio streams with the Direct API (`expect_stream_rx` for the answer's `x-ssrc-range`), which is how the echo bot's audio got through. Video (100-SSRC ranges per line) is not declared yet.
- **turn-client-proto:** not used yet (host candidate only). When TURN is added, pin `>= 0.7.3`, and take the TCP ChannelData padding fix (#116, merged, unreleased) from git for TCP/TLS 443.
- Later, not checked: low-fps screenshare reorder stall (#1033), RED across reinviteless updates (PR #1122), BWE recovery (#1104).

Sources: crates.io pages for `str0m`, `dimpl`, `is`, `rtc`, `webrtc`, `turn-client-proto`; github.com/algesten/str0m, github.com/webrtc-rs/rtc, webrtc.rs/blog/2026/01/31/async-friendly-webrtc-architecture.html, github.com/firezone/firezone (rust/), github.com/ystreet/turn-proto.

## 10. Open questions (status after the 2026-11-04 captures a–d)
1. **Calling Trouter registration: answered** (startup netlog, §4). Its own socket (`ua:"SkypeSpaces"`), registered as `appId:"SkypeSpacesWeb"`, `templateKey:"SkypeSpacesWeb_2.6"`, `context:""`, TTL 3600. Verified live by M9: on such a socket every `callAgent/…` callback of our calls arrives (§12).
2. **Token: confirmed.** epconv, conv, cc and broker all accept `X-Skypetoken` (no 401, no retry) (§3).
3. **Client header and body values: confirmed.** These are the exact `X-Microsoft-Skype-Client`, `endpointCapabilities: 73463`, `clientEndpointCapabilities: 114259690` and `endpointMetadata: {holographicCapabilities:3}` (§3, §6a). **Corrected:** there is no `applicationType`.
4. **Meeting join URL: confirmed for Meet now.** MT `POST /beta/me/calendarEvents/privateMeeting/schedulingService/create` returns the `19:meeting_…` thread, the `meetup-join` link and `shortJoinUrl` (meetingCode + passcode). epconv with `groupChat.threadId` + `meetingInfo{tenantId, organizerId}` returns the `conversationController`, and the join is POSTed there (§5d). The `evt 115` push repeats `conversationController` + `groupContext` + `meetingInfo`. **Still open:** for an existing *scheduled* meeting we assume the same epconv call with the event's thread id and organizer, but it hasn't been seen.
5. **TURN: answered.** Hosts `gateway-eu.az.relay.teams.cloud.microsoft` (UDP 3478, TCP 443, TLS 443) from capture d and ECS `MDN_TRAP`; credentials from `GET https://teams.cloud.microsoft/trap/tokens` (`X-Skypetoken`, `api-version: 2`), **TTL 604800 s** (§7). The offer carries no relay candidate, so TURN is only a fallback.
6. **Wire SDP: confirmed both ways** (§7). Ours has 13 m-lines and one host candidate. The MP's has no ICE-lite, relay-type candidates on UDP 3480 / tcp-pass 3478 with `MTURNID`, `setup:passive`, its own PT numbers, `x-source-streamid`, `x-plaza-msi-range` and `x-mediabw`.
7. **Screenshare path: confirmed reinviteless** in captures b, c and d (one `setRemoteDescription` per call). It is `updateParticipantProperties{screenSharerAttributes}`, then `updateMediaDescriptions` with mid 11 `sendonly` and tag `<participantId>;ss_N` (§5f). The camera works the same way (mid 1, tag `v_1`, plus `applyChannelParameters`).
8. **MCP JSON schemas: still open.** They travel inside DTLS/SCTP and are in no capture. They need our own client (M10) or a DevTools hook on `RTCDataChannel.send`/`onmessage`.
9. **ECS overrides: answered by the SDPs.** AV1 is offered, and the MP accepts it on the sharing line. Multi-stream is on (6 + 4 video slots). RED is on and `SATINFB` is offered and accepted first. The reinviteless maxima are still open.
10. **Acks and keepalive: confirmed.** `callAcceptanceAcknowledgement` is the Trouter **reply body**; there is no `mediaAnswer`/`mediaAcknowledgement` for a meeting join; `callKeepAliveInterval` is 2700 s (§5g).
11. **1:1 call to a person:** probably epconv + `/add` like the test call. **Not verified.**

12. **Roster without media: answered by M9 (live).** The server does not list us until media connects (§12). **Answered by M10 (live):** once ICE+DTLS connect, `rosterUpdate` lists our endpoint `in call` within 0.1–1.5 s (§13). The data channel is not needed for that.

### Next capture (only if needed)
The registrar POST and TRAP are answered by `startup-netlog.json`. Nothing else is needed for M9/M10 except the MCP content, which cannot be captured this way.

## 11. CAPTURE CHECKLIST (for Boss)

**Ground rules:**
- **No colleagues.** Every scenario is you alone.
- Use the **web client** (`https://teams.cloud.microsoft/v2/`) in Chrome or Edge, in a fresh window with only one Teams tab.
- Hang up within a minute or two.
- The files contain tokens: save them only under `captures/`, which is gitignored. Never paste them anywhere.

**One-time setup, before each scenario:**
1. Open a new tab with `chrome://webrtc-internals` (`edge://webrtc-internals` in Edge). Leave it open: it records all PeerConnections from then on.
2. In the Teams tab, open DevTools (⌥⌘I), then go to the **Network** tab:
   - tick **Preserve log**, leave **Disable cache** unticked, and set the filter to **All**
   - click the clear button (🚫) so the HAR only holds this scenario.
3. Reload the Teams tab (⌘R) with DevTools open, so that the Trouter websocket and its registration are captured from the start. Wait until chats have loaded.

**Scenario (a): Meet now, alone in an empty meeting**
1. Calendar → **Meet now** (top right) → keep the camera off and the mic on → **Join now**.
2. Stay about 30 s. Toggle **mute** once, then unmute. Turn the **camera** on for about 5 s, then off.
3. Open the participant list and close it. Optional: raise your hand, then lower it.
4. **Leave**. Wait 5 s.
5. Save the files:
   - DevTools Network, right-click → **Save all as HAR with content** → `captures/call-a-meetnow.har`
   - In webrtc-internals, click **Create a WebRTC-Internals dump** → **Download the PeerConnection updates and stats data** → `captures/call-a-webrtc.txt`
6. Websocket frames: in DevTools Network, filter **WS**, click the `trouter…` connection, open the **Messages** tab, then right-click → **Copy all** (or "Save all as HAR" already includes the frames in recent Chrome). Paste into `captures/call-a-trouter.txt`.

**Scenario (b): Test call (echo service)**
1. Settings (…) → **Settings** → **Devices** → **Make a test call**. If the web client doesn't offer it, skip this and note "no test call on web".
2. Follow the bot's prompt: speak, listen to the playback, and let it hang up.
3. Save the files as `captures/call-b-testcall.har`, `call-b-webrtc.txt` and `call-b-trouter.txt`, as in (a).

**Scenario (c): Screenshare in the empty meeting**
1. Do (a) steps 1–2 (new Meet now). Then **Share** → share **one window** (for example a Finder window) → keep sharing about 20 s → **Stop sharing**.
2. Share once more (a whole screen this time) for about 10 s, stop, then **Leave**.
3. Save the files as `captures/call-c-share.har`, `call-c-webrtc.txt` and `call-c-trouter.txt`.

**Also useful (optional):**
- Repeat (a) with the camera on from the start, saved as `call-a2-*`. This shows how video is set up.
- Repeat (a) with **mitmproxy against the desktop app** (plan M8 bullet 2) later. Not needed for M9.

**What I will extract:**
- epconv request/response bodies and headers (token type, `X-Microsoft-Skype-Client`)
- the registrar POST for calling
- every `callAgent/…` push
- the TRAP token URL
- our MS-SDP offer and the MP's answer
- `updateEndpointState` (mute), the screenshare renegotiation, and leave.

## 12. M9: our own signaling, live (2026-11-04)
Code: `crates/teams-core/src/calling.rs` (pure builders/parsers + async calls, unit-tested on capture-shaped payloads) and `probe call meetnow|echo [secs]`. Five live runs against Boss's tenant, all alone (one echo test call, four Meet now meetings with nobody invited), each ended by our `leave` (204) and the server's `call/end` `CallEndReasonLocalUserInitiated`.

Observed sequence (`probe call meetnow 30`, times from start):
```
 1.02 calling Trouter connected (ua SkypeSpaces) + registered (SkypeSpacesWeb_2.6) → 2xx
      (2× trouter.message_loss right after connecting: harmless, nothing to resync)
 2.16 POST MT schedulingService/create                  → 201, 19:meeting_… thread, shortJoinUrl
 2.62 POST epconv (meeting, no SDP)                     → 201, conversationType scheduledMeeting, 29 links
 2.84 ⇐ conversation/conversationUpdate ×4 (by 3.3 s)
 2.89 POST conversationController (join + our offer)    → 200 after 0.27–0.50 s, roster {participants:{}}
 3.65 ⇐ call/acceptance (gzip): MP SDP answer, 13 m-lines, setup:passive, no ice-lite, relay candidates
      UDP 3478 + tcp-pass 3478 (v4 and v6, MTURNID), callKeepAliveInterval 2700
      ⇒ our Trouter reply 200 with callAcceptanceAcknowledgement (accepted: no retry, no error)
 5.14 POST links.updateEndpointState (seq 1, post-join)  → 200
 8.95 POST updateEndpointState {isMuted:true}            → 200
12.95 POST updateEndpointState {isMuted:false}           → 200
15.95 POST callAcceptance.links.callLeg {callParticipantUpdate:{}} (keepalive) → 200
15.96 POST links.getAllParticipants {from}               → {"participants":[]}
32.89 POST links.leave                                   → 204
32.98 ⇐ call/end {code 0, CallEndReasonLocalUserInitiated}
```
- **Echo test call:** epconv with the offer → 201 `adHocMeeting`, 32 links; `POST links.addParticipantAndModality` (the `28:` echo bot) → 202, but only after **~8.8 s** (run 1 stamped callbacks at print time, so whether `call/acceptance` came before the 202 is not known; it was there when the POST returned). Mute, keepalive and leave as above.
- **What the MP does without ICE:** nothing visible. It answers, never sends a packet to our host candidate (0 UDP packets; it couldn't reach a LAN address anyway), and **kept the media-less call for the full 120 s** run (the longest allowed) without `call/end`. No ICE timeout was observed within 2 minutes.
- **Roster: we are not in it without media.** No `rosterUpdate` callback, no root `evt 115` (`ACTIVE_CALL_STARTED`), and `POST getAllParticipants` (`{from}` body; GET is 405) returns `{"participants":[]}`. In capture d the web client's first `rosterUpdate` and `evt 115` came about 1 s after `call/acceptance`, i.e. once ICE+DTLS connected. So **appearing in the roster needs media connectivity**; it moves to M10's verify. (The cc `activeModalities.call.links.participants` GET answers 401 "SEAL artifact validation exception", subCode 71005: it needs a token we don't have.)
- The callbacks reach the calling socket we registered; the chat socket is not involved. The broker `subscribe` long-poll was kept running; it never carried a message.
- **Not done by us:** the thread `PUT`s (topic, meeting, alerts), presence `InACall`, `updateEndpointMetadata`, `updateParticipantProperties` (aiVoiceConsent) that the web client sends after joining; joining real scheduled meetings; incoming calls.
- Side effect: each Meet now run leaves a "msteams-rework probe" meeting chat in the chat list (as Meet now does in Teams).

## 13. M10: media transport, live (2026-11-04)
Code: `crates/teams-media` (new): `msdp` (pure, unit-tested: the MP's MS-SDP answer → ICE credentials, fingerprint, setup, standard candidates, per-line PTs by codec name, `x-ssrc-range`, `x-source-streamid`) and `Media` (str0m 0.25, `aws-lc-rs` backend, RTP mode, on its own thread with our host-candidate UDP socket). `probe call meetnow|echo` now starts it on `call/acceptance`.

**How the SDP is translated:** our offer is still the M9 MS-SDP builder (`calling::offer_sdp`), which the server accepts as is. It carries str0m's ICE ufrag/pwd, str0m's DTLS fingerprint and the audio SSRC we send with. str0m never sees SDP: the answer is parsed by `msdp::parse_answer` and applied through str0m's **Direct API**:
- `set_remote_ice_credentials`, `set_remote_fingerprint`, ICE controlling (we are the offerer), `start_dtls(active)` because the MP answers `setup:passive`.
- The MP's candidates as standard ones: `UDP` → `udp`, `tcp-pass` → `tcp … tcptype passive`, `MTURNID <id>` dropped. Only UDP candidates of our address family are added.
- Audio: `declare_media("0")`, `declare_stream_tx(<our offer's SSRC>)`, `expect_stream_rx` for the answer's `x-ssrc-range` (1000). The extension ids are the offer's (2 abs-send-time, 3 transport-cc, 4 mid). Opus is PT 111 on both sides. Other PTs (CN 120, telephone-event 101, H.264 107…) are only parsed, matched by codec name.
- We send one 20 ms Opus silence frame (`F8 FF FE`) every 20 ms from DTLS-up. No real audio is sent. The data channel is not opened.

Observed (`probe call meetnow 30`, run 1, times from start):
```
 3.15 POST conversationController (join + offer)        → 200
 3.52 ⇐ call/acceptance: MP answer; candidates UDP 3478 + tcp-pass 3478 (v4, v6); media started
 3.52 ICE Checking
 3.58 ICE Completed                                      (+0.06 s)
 3.69 Connected (ICE + DTLS), DTLS 1.2, MP 52.115.x.x:3478 (+0.17 s after acceptance)
 5.23 ⇐ rosterUpdate: 1 participant, our endpoint "in call"
 5.28 ⇐ root evt 115 ACTIVE_CALL_STARTED (this call)
 9.20 ⇐ rosterUpdate: our endpoint "muted"  (after our updateEndpointState)
13.20 ⇐ rosterUpdate: "unmuted"
16.27 POST getAllParticipants → {"participants":[]}   (still empty, see below)
33.22 POST leave → 204, ⇐ call/end code 0, evt 116
```
- **Verified (4 runs: 2 Meet now, 2 echo test calls, each alone, under 1 min, always left):** ICE connects to the MP's public relay address from our LAN host candidate through home NAT, in 40–70 ms. The MP sees us as peer-reflexive; our host candidate alone is enough. DTLS 1.2 with dimpl (so the MP's certificate is ECDSA) completes 100–220 ms after the answer. SRTP works both ways: the MP sends RTCP and the echo bot's audio, and accepts ours. The MP's port was 3478 in two runs and 3480 in two.
- **Roster:** our endpoint shows up in `rosterUpdate` `in call` 0.1–1.5 s after DTLS, and mute/unmute show in the roster. evt 115 came in 3 of 4 runs (not in the last echo run). **`POST getAllParticipants` stays `{"participants":[]}` even while we are in the roster**, so it is not a roster source for small meetings (probably large-meeting paging). The roster comes from `rosterUpdate`.
- **Echo test call:** the bot (`28:cf28…`) joins the roster `in call` about 1.9 s after our media is up. It sends audio back on SSRC 1000 / PT 111: **1147–1413 RTP packets, 80–89 KB of payload, in 30–40 s** (not played back). Its `/add` POST took 8.5 s while our media was still down (run 2; M9 saw 8.8 s), and **1.33 s when media was started on `call/acceptance` in parallel** (run 3). So the add waits for our media.
- Packets: about 25 packets/s out (Opus silence and RTCP/STUN) and 5/s in (RTCP/STUN) when alone. With the echo bot, 40–50/s in.
- **CPU (whole probe process including Trouter, HTTP and TLS, `/usr/bin/time -l`):** release build, Meet now (run 4): 0.24 s user + 0.56 s sys over 41.8 s wall = **1.9 % of one core**, 25 MB max RSS. Debug build, echo call with incoming audio (run 3): 0.96 + 0.65 s over 36.4 s = 4.4 %, 31 MB. Most of it is system time: the media thread wakes at least every 20 ms (the silence frames) and every 1–50 ms on socket timeouts.
- **Data channel / MCP: not needed** for the roster or admission (Meet now with no lobby); not opened, so the MCP payloads are still unseen.
- **Not done:** TURN (TRAP, UDP 3478 / TCP+TLS 443) and ICE-TCP; receiving video; a real audio source; the data channel and MCP `syn`. The direct UDP path never failed, so the fallback was not needed to pass. Networks that block UDP will need it.

## 14. M11 step 1: call audio and the in-app call screen (2026-11-04)
Code: `crates/teams-media` gained `opus` (a thin libopus wrapper), `jitter` (pure, unit-tested) and `audio` (devices and the pipeline); `app/src/call.rs` (the call screen) and `Backend::start_call` (the call runner).

**Pipeline** (all 48 kHz mono, 20 ms frames, on the existing media thread's 20 ms tick):
- **Send:** mic (cpal, the device's own rate and channel count: we never change a device's rate) → downmix → linear resampler → Opus (VoIP, 32 kbit/s, inband FEC on with a 10 % expected loss so FEC is actually emitted) → RTP PT 111 on our offer's SSRC. Muted = nothing encoded or sent since 2026-11-06 (§24; the server learns it from `updateEndpointState`). A talking flag (frame RMS > about -40 dBFS, held 300 ms) drives our talking ring.
- **Receive:** Opus RTP (PT 111 only; CN and telephone-event are ignored) → jitter buffer keyed by str0m's extended sequence number: waits for 3 packets (60 ms), plays in order, recovers a single loss from the next packet's FEC when that packet is already there, else Opus PLC; after 5 concealed frames on an empty buffer (DTX, sender gone) it plays silence and primes again; capped at 15 packets (oldest dropped). Decoded PCM is queued per 20 ms, so packets longer than 20 ms work too. → resampler to the speaker's rate → upmix → cpal. The speaker queue primes at 40 ms and is capped at 200 ms (clock drift).
- **libopus:** linked statically from Homebrew (`brew install opus`; `.cargo/config.toml` sets `OPUS_LIB_DIR`/`OPUS_LIB_STATIC` for `opusic-sys` without its cmake build), so the `.app` needs no extra library. cmake was not available; the bundled build (`opus` crate defaults) would need it.
- **Echo cancellation and noise suppression:** opt-in since 2026-11-04, see below. Without them (the default) the path is the plain cpal one above, unchanged.

**Echo cancellation and noise suppression (2026-11-04, both off by default).** Settings → Devices has two switches, saved with the device choices (`Settings::{echo_cancellation, noise_suppression}`, carried as `audio::Processing` in `AudioConfig`). A switch flipped during a call applies to it at once (`CallHandle::set_processing` → `Running::set_processing` → `audio::Controls`).
- **Echo cancellation = Voice Processing IO** (`crates/teams-media/src/vpio.rs`): one `kAudioUnitSubType_VoiceProcessingIO` unit for the mic (element 1, input callback + `AudioUnitRender`) and the speaker (element 0, render callback). Both client formats are 48 kHz mono f32, so the unit does the device conversion and our resamplers are 1:1. The queues, the 40 ms speaker prime and the underrun count are shared with the cpal path (`audio::{push_mic, Speaker}`), and the 20 ms clocking, jitter buffer and Opus FEC/PLC are untouched. It is used only when echo cancellation is on and the mic is the source (`audio::io_for`, unit-tested); a test tone or silence keeps the cpal path. If the unit fails to open, the call falls back to cpal and reports `echo cancellation: …`.
  - **Devices:** a picked mic or speaker is set with `kAudioOutputUnitProperty_CurrentDevice` (Global scope, element 1 for the mic, element 0 for the speaker), after mapping the cpal id `coreaudio:<UID>` to an `AudioDeviceID` with `kAudioHardwarePropertyTranslateUIDToDevice`. A device that is gone falls back to the system default. **Never on official Teams' virtual device** (`MSLoopbackDriverDevice`, "Microsoft Teams Audio"): VPIO opened on it several times in a row left coreaudiod not answering new clients (even `osascript get volume`; needed `sudo killall coreaudiod`). `io_for` keeps that device on cpal, and `probe audio-bench` refuses it. Only the built-in mic and speakers were tested; Bluetooth headsets and USB devices were not.
  - **Live switch:** the media thread closes the old devices and opens the new ones on the next frame. Opening VPIO takes about 1–1.5 s and blocks the media thread for that long, so there is a gap of about 1 s in both directions (measured in the bench, not in a call).
  - **Device switch (2026-11-19):** the call screen's Mic menu picks another mic or speaker during the call (`CallHandle::set_devices` → `audio::Controls::devices`); the media thread reopens the devices the same way on the next frame. A tone or discarding sink (automated runs) is kept. Not yet tried with a real switch in a call.
  - **Built-in processing:** VPIO always adds its own noise suppression and AGC. AGC can be switched separately (`kAUVoiceIOProperty_VoiceProcessingEnableAGC`, on by default and left on; switching it off did not change the CPU cost). Noise suppression cannot: `kAUVoiceIOProperty_BypassVoiceProcessing` turns everything off, echo cancellation included. Our noise suppression switch therefore stays independent (RNNoise, below) and applies on top of VPIO.
  - **Ducking of other apps:** VPIO lowers other audio on its output device. `kAUVoiceIOProperty_OtherAudioDuckingConfiguration` (macOS 14+) is set to `{advanced: false, level: Min}`. The legacy `kAUVoiceIOProperty_DuckNonVoiceAudio` (2102) is rejected on macOS (`-10879`). Measured once (another process played -9 dBFS noise through the same device and recorded it back): default ducking takes **-60 dB** off, `Min` **-16 dB**, `Min` with advanced ducking -19 dB, `Max` mutes it. So music still plays during a call with echo cancellation on, about 16 dB quieter, and this cannot be turned off.
  - **Mic modes:** macOS's Control Center mic mode (Standard, Voice Isolation, Wide Spectrum) applies to VPIO apps and only the user can change it. We log the active mode when the unit starts (`vpio: started (agc …, mic mode standard)`).
- **Noise suppression = RNNoise** (`nnnoiseless` 0.5, pure Rust): on the 48 kHz mic frames before Opus (two 480-sample frames per 20 ms, on the 16-bit scale), in both paths. It starts and stops live, and its state is dropped when switched off. Unit test: fan-like (brown) noise at -35 dBFS comes out at least 20 dB quieter after a second. Seen on synthetic noise: brown noise -35 → -82 dBFS, white noise much less (-15 → -16, -25 → -28 dBFS), because RNNoise is trained on real noise. In the bench, the quiet room's mic floor went from -58 to -90 dBFS.
- **Measured** (release `probe audio-bench`, no call, built-in speakers at volume 25 %, playing through the call pipeline, Opus both ways; levels are the mean mic RMS after 2 s):
  - **Echo** (what the mic would send while our speaker plays): tone -39 → **-66 dBFS** with echo cancellation (27 dB less), white noise -41 → **-61 dBFS** (20 dB less). The canceller converges within about 1 s.
  - **CPU** (steady state, 20 s from `ps` after 6 s, % of one core): plain 4.6 %, + noise suppression 6.2 % (RNNoise ≈ 1.6 %), echo cancellation 18.4 %, both 20 %. VPIO costs about 14 % of a core on this Mac, on top of the 1.9–6.4 % M11 call baseline. VPIO's AGC raises the quiet-room floor (-77 → -51 dBFS in one run), but the room was not quiet enough for the floor numbers to be reliable.
  - **Not measured yet** (paused 2026-11-04 by Boss: no sound in the evening): the echo bot call with and without echo cancellation, an external noise source (a fan file through `afplay`) with noise suppression in a call, and CPU in a real call. Boss will also judge by ear. To measure: `probe call echo 60 --audio [--aec] [--ns]` prints the mic's `mean` level each 5 s, and `probe audio-bench <secs> --play tone|noise|none [--aec] [--ns] [--toggle]` runs without a call.

**Live (Boss's tenant, alone or with the echo bot only):**
- `probe call echo 45 --tone` ×2: the bot plays its prompt (≈6–12 s), records, then plays back our 440 Hz tone at **-23 dBFS RMS, exactly what we sent** (-23 dBFS): the full encode → MP → bot → decode path works. 1391–1406 packets decoded per 45 s, 0 FEC, 10 PLC (the 5-frame tail after each talk spurt), 0 late, 0 overflow.
- **The echo test call creates no chat:** before/after comparison of the chat service conversation list: no new conversation. Boss's existing 1:1 with the echo bot (`19:<me>_cf28171e…@unq.gbl.spaces`, created 2023) moves up in the list (it has no messages). A call-history entry is expected, like Teams.
- **CPU:** optimized build (dev profile at opt-level 3, debug keychain), echo call with tone + Opus both ways, whole probe process: 2.27 s user + 0.98 s sys over 51 s = **6.4 % of one core**, 24 MB max RSS (M10 with constant silence frames: 1.9 %). Opus at default complexity is most of the difference. The `--audio` (mic + speaker) path was not measured.
- The app's call screen (echo test, and the dev Meet now, both with a test tone through `PARLEY_DEBUG_CALL_AUDIO=tone`): roster updates (deltas merged by MRI), timer from media up, Mute → `updateEndpointState {isMuted:true}` 200 and the roster shows us muted, Leave → 204, SIGTERM → leave then exit.
- **One dev Meet now** ("msteams-rework dev meeting"), created once and rejoined: its join info is in `target/tmp/m11-meeting.json` (gitignored). `probe call meetnow` rejoins it; the app joins it with `PARLEY_DEV_MEETING=<that file>`. (Since 2026-11-04 the file lives in `~/Library/Application Support/msteams-rework/dev-meeting.json`, shared by every worktree; `probe call dev-meeting-restore` rebuilds it read-only, and `probe call meetnow` refuses to create a new Meet now without `--create-new`.)

## 15. M12: screen sharing out (2026-11-04)
Code: `crates/teams-media`: `screen` (macOS: ScreenCaptureKit + VideoToolbox), `share` (pure: rate control, frame decisions), `h264` (pure: RTP packetization); the media thread sends mid 11; `calling::Call::start_sharing`/`stop_sharing`; the app's Share button, picker, red bar and outline (`app/src/call.rs`, `share_picker.rs`, `platform::ShareOutline`); `probe call meetnow --share <display|title>` and `probe share-bench`.

**Signaling (reinviteless, capture c, §5f):**
1. `POST conversation.links.updateParticipantProperties` `{from{id, endpointId, participantId}, to:[{id:<me>, propertyBag{screenSharerAttributes{sequenceNumber:1, value{source:1}}}}], links{updateParticipantPropertiesStatus:<cb>}, operationId}` → 202. `sequenceNumber` stayed 1 for both shares in the capture.
2. `POST callAcceptance.links.updateMediaDescriptions` `{UpdateMediaDescriptions{mediaDescriptions{descriptions:[mid 1–6 recvonly, {mid:"11", direction:"sendonly", label:"applicationsharing-video"}], negotiationTag:"<participantId>;ss_<N>", requestId}}}` → 200 `{code:0, phrase:"Success."}`. `requestId` continues from the join offer's 1; N counts shares.
3. Stop: the same list with mid 11 `recvonly` and the same `ss_<N>` tag. No `updateParticipantProperties` on stop.
4. **Sharing again in the same call (2026-11-04):** the signaling repeats unchanged (`sequenceNumber` 1, tag `ss_<N+1>`, both 202/200), on the **same** mid 11 SSRC (the offer is the only SDP of the call). The RTP sequence numbers and timestamps on that SSRC must **continue** from the previous share, as a browser's sender does across `replaceTrack`. We used to restart them at random for each share: whenever the new sequence number fell behind the last share's, the MP dropped every packet (SRTP replay window / rollover guess). Its RR kept the old highest sequence number for the whole share, it sent no PLI, and the official client showed the share spinner, then a dark stage. When the new number happened to land ahead, the share worked, so it failed about half the time. Measured before the fix (probe, `--shares 3`): share 1 seq 32778→33465, RR followed; share 2 restarted at ≈10094, RR stuck at 33465 for 23 s; share 3 restarted at ≈58430 and worked. Fixed by one `share::RtpClock` per call (sequence number, 90 kHz timestamp from the media start). After the fix, 3 shares in one call: RR highest seq 2187→3228, 3330→3725, 3920→4376, 0 lost, NACKs on shares 2 and 3 answered from the RTX cache (str0m's cache also ignores packets numbered below what it has already seen, so random restarts broke NACK repair as well). The MP sends PLI/FIR only on the call's first share; each share's first frame is a keyframe anyway. The captures have no stop→start of the same source with RTP stats (capture c shares twice, but its stats dump has no outbound share frames), so continuity is reasoned from the protocol, not observed in the web client.
- Not sent (the web client does): presence `Presenting`/`DoNotDisturb` PUT at start and `InACall` at stop.
- Other clients see it in `rosterUpdate`: our endpoint's `call.mediaStreams` gains `{type:"applicationsharing-video", sourceId:212, direction:"sendonly"}` (`Endpoint::sharing`).

**Frozen share after a re-share (2026-11-06):** in a real call, Boss's friend (official client) saw the share frozen on a 10:33 menu-bar clock until 11:04. Our process logs nothing to disk, but macOS's unified log keeps ScreenCaptureKit (replayd's 5 s health count per capture session) and VideoToolbox (every property set) for our process, which gives the timeline:
- Share 1 (display, 10:29:15–10:33:56): replayd counted ~73 frames per 5 s to the end, the encoder ran at 2.27–2.4 Mbit/s with 0 dropped and no errors, and it ended with Parley's own `stopCaptureWithCompletionHandler` (Stop sharing; no `didStopWithError`).
- The three re-shares (10:52:05 display, 10:52:30 window, 11:03:15) each ran their whole life at exactly **100 kbit/s, 5 fps**: `share::Adapter`'s target before the MP's first request. The MP never asked for them, so every frame was dropped (`ShareStats::unasked`) and the viewer kept share 1's last frame.
- Ruled out with evidence: SCK stopping (it counted frames until our stop; when SCK does stop it calls `didStopWithError` and the app ends the share), display sleep or lock (pmset: the display stayed on from 09:11, Caffeine held it), encoder errors, bandwidth (2.4 Mbit/s), a full channel (it is unbounded). SCK only delivers frames on change (window captures mark every frame complete), and we repeat the last frame every second and force keyframes on PLI/FIR, so an idle screen is not frozen. A 300 s `share-bench` of a window with a clock: one new frame per clock tick for 300 s, 434 encoded, 0 errors, and the decoded clock advances throughout.
- **Repro (dev meeting, two probes):** viewer `PROBE_KEEP_SHARE=1 probe call meetnow 120 --watch` stays subscribed through a stop, like a client that kept its share stage; sharer `probe call meetnow 100 --share <title> --shares 3`. The MP then often asks for no re-share at all: before the fix, the re-share sat at 100 kbit/s with 0 frames sent while the MP sent 10 PLI/FIR for it.
- **Fix:** the media thread keeps the MP's last share request (max-br, max-fps) for the whole call and starts each new share with it: sent at once, keyframe first; a new request still replaces it. After the fix, shares 2 and 3 got no request and the viewer still decoded them, its clock moving (11:47:16 → 11:47:32 → 11:47:41 in share 3).
- Warn logs now cover every stop and error path of a share: SCK `didStopWithError` (and the media thread ending the share), `updateConfiguration` errors, `encode_frame` and encoder output errors (1st, 2nd, 4th… of a share), `VTSessionSetProperty` failures, and a share still unasked after 50 frames (~10 s).
- Open: why the official client did not end the share stage at the 10:33:56 stop (the same stop signaling ends it for our probe viewer: its roster shows the share gone). Not checked with the official client as the viewer.
- Test caveat: replayd identifies an unbundled binary by its executable path, and when one such process disconnects it stops every capture of that identity (seen: a second `probe share-bench` exiting stopped the first one's stream, with `didStopWithError`). Run one capturing probe per binary at a time.

**Offer:** mid 11 now carries our sharing SSRC and an RTX SSRC as `a=ssrc-group:FID <ssrc> <rtx>` (as the browser does), with `x-ssrc-range` the main SSRC only.

**Media:** we send H.264 on the MP's **PT 107** (RTX PT 99) on our mid 11 SSRC. str0m's codec table is fixed when the engine is built, before the answer, so 107/99 are registered up front and checked against the answer's mid 11 (`H264` must be 107, otherwise sharing is refused with a clear error). str0m stays in RTP mode (audio needs it) and keeps its H.264 packetizer private, so `h264::packetize` does RFC 6184 mode 1: single NAL units, FU-A above 1000 bytes, marker on the last packet of the access unit; SPS and PPS go in front of every keyframe. BWE is on (TWCC, seeded at the web client's 600 kbit/s `sendSideBWSeed`); its desired rate is the sharing ceiling only while sharing, 64 kbit/s otherwise (no probing during audio-only calls). NACKs are answered from str0m's RTX cache (1024 packets, 3 s). **Known gap:** once BWE has an estimate (after the first share), str0m pads up to 50 kbit/s (about 145 small packets/s) on any sending media that has TWCC, until the call ends; it has no per-media switch, so stopping that needs a str0m change. Before the first share there is no padding.

**Pipeline (macOS 14+):**
- **Capture:** SCK, one display (our own windows excluded, so the call screen and the red outline are not in the picture) or one window (desktop-independent). SCK scales on the GPU to fit **1920×1080** (Teams' `getDisplayMedia` maximum; a 16:10 Retina display becomes 1662×1080), NV12 limited range, **sRGB with the BT.709 matrix** (`colorSpaceName`, `colorMatrix`), cursor shown, queue depth 5, `minimumFrameInterval` = 1/fps so SCK paces the capture itself.
- **Only changed frames:** SCK marks unchanged display frames `idle`, but **window captures come back `complete` with the whole window dirty on every frame even when nothing changed** (measured: a window drawn once gave 29 "complete" frames/s with a full-window dirty rect). So every complete frame is compared with the previous one (both NV12 planes, row by row, first difference stops it); identical frames count as idle. Unchanged content is re-sent once per second (like Chrome's zero-hertz screencast mode), and a keyframe request re-encodes the last frame at once (a 50 ms tick, since SCK delivers nothing when idle).
- **Encode:** VideoToolbox hardware H.264, Constrained Baseline (auto level), real-time, no frame reordering, **low-latency rate control** (falls back without it if refused), keyframes only on request (PLI/FIR) plus a 120 s safety interval, and **quality refreshes** (below). The SPS carries a VUI colour description: BT.709 primaries, transfer and matrix, limited range.
- **Adaptation (`share::Adapter`, media thread):** target = 85 % of min(TWCC estimate, MP's REMB), clamped to 100 kbit/s – 2.4 Mbit/s (`b=AS:2400`). The frame rate follows the bitrate (5 / 10 / 15 / 24 / 30 fps at < 300k / 700k / 1.5M / 2.2M / above), and the content caps it: **15 fps** (Teams' `contentHint "text"`) unless frames with new content arrive at least at 80 % of the capture rate for 2 s (video, scrolling), which allows up to 30. Keyframes at most every 500 ms however many PLI/FIR arrive.
- **Quality refresh (`share::refresh_due`):** repeats of an unchanged picture are skip frames, so static text keeps the quality of the frame that last changed it, which is poor after a scroll or for the first keyframe (sent while the estimate still ramps up from 510 kbit/s). Once the content has been still for 700 ms and either changed since the last keyframe or the bitrate grew by half since then, the last frame is re-encoded as a keyframe at the current bitrate. Keyframes of the last one's size are limited to 20 % of the bitrate (200 KB at 2.4 Mbit/s: one per 3.3 s at most).
- **Ends by itself:** SCK's `didStopWithError` (window closed, permission revoked) → `MediaEvent::ShareStopped` → the backend sends the stop `updateMediaDescriptions` and the UI returns to normal.

**Permission:** `CGPreflightScreenCaptureAccess` / `CGRequestScreenCaptureAccess`. The first request shows the system prompt; afterwards macOS only lists the app in System Settings → Privacy & Security → Screen & System Audio Recording, and a new grant needs an app restart. The call screen explains this and links there. A command-line process (the probe) must touch CoreGraphics once (`CGMainDisplayID`) before SCK or the TCC calls, or it asserts `CGS_REQUIRE_INIT`.

**Offline benchmark** (`probe share-bench`, release, no network; capture + encode + packetize; synthetic window `tools/share-test-window.swift`, 1920×1264 px → 1640×1080; 60 s, `top` 1 s samples; Boss's meeting was running on the same Mac): static pattern **2.5 % CPU, 17 MB**, 3.2 fps sent (repeats), 70 kbit/s; moving pattern (scrolling text + moving bar at 60 Hz) **4.2 % CPU, 18 MB**, 28 fps, 2.3 Mbit/s. SCK's own work is in `replayd` (+1.5 % over a no-capture baseline) and WindowServer (+≈9 %, noisy). Live numbers: progress.md.

**Picture quality (2026-11-04, after Boss saw "text a little blurry, colours a bit faded" from Teams/phone):** measured offline by decoding our own stream (`probe share-bench … --dump out.h264`, ffmpeg).
- **Faded colours = a colour space mismatch, not range.** SCK's default output is the display's colour space (Display P3 on the M28U), and the SPS had no colour description, so receivers read P3 values as BT.709/sRGB. Decoded colour bars before: sRGB green came out as (102, 251, 65), cyan (97, 252, 255), red (241, 54, 17); after (`colorSpaceName` sRGB, `colorMatrix` BT.709, VT `ColorPrimaries/TransferFunction/YCbCrMatrix` = ITU_R_709_2): (0, 255, 1), (0, 254, 255), (255, 0, 0); summed error over 8 bars 505 → 54. The range was already right (limited: white Y 235, black 16). ffprobe now shows `color_range=tv, color_space/transfer/primaries=bt709`.
- **Blurry text, three parts:** (1) the 5K display (5120×2880 backing) is downscaled 2.67× to 1080p; SCK's GPU scaler is as good as ffmpeg area/lanczos (no gain from scaling ourselves), and a 2560×1440 encode is visibly sharper. (2) The encoder at 2.4 Mbit/s is fine for static text (keyframe 43 dB against a QP-15 reference, same by eye). (3) **But static content was never improved after its first keyframe**: a live share starts at a 170–510 kbit/s target, the first keyframe then scores 34.5–35.8 dB (visibly blocky), and the 1 s repeats are skip frames (+0.3 dB). Fixed by the quality refresh above: with a 510 kbit/s → 2.4 Mbit/s ramp the static picture goes 35.8 → 42.4 dB after one refresh.
- **Resolution stays at most 1920×1080 by default (Auto):** the MP answers `max-fs=3600` (720p) and the web client already exceeds it by rewriting the fmtp to `42C02A` (level 4.2, at most 8704 macroblocks ≈ 1080p), and its `getDisplayMedia` asks for at most 1920×1080. 2560×1440 needs level 5.0 (VideoToolbox picks it), beyond what any Teams client is known to send, so it is only an opt-in setting (below) until a receiver (phone, Teams desktop, web) is seen to show it. The captures have no outbound screenshare stats with frames (call d's sharing SSRC encoded 0 frames), so the web client's actual bitrate/QP is unknown.

**Settings → Screen sharing (opt-in caps, 2026-11-04):** Resolution Auto / 1080p / 1440p / 4K-native (Auto = 1080p; "native" = the source's pixels up to 4096×2304, H.264's largest frame, level 5.1 from VideoToolbox) and Frame rate Auto / 15 / 30 / 60 (Auto = 30). `share::Quality` carries the caps to `Running::start_share`; the bitrate ceiling is `share::ceiling` = 2.4 Mbit/s × max(1, pixels / 1080p) × max(1, fps / 30) (1440p60 8.5 Mbit/s, 4K60 21.8 Mbit/s), which is also str0m's BWE maximum; the frame-rate ladder reads the bitrate relative to that ceiling and stretches to the cap (`share::capped_fps`); still content stays at 15 fps or less. Auto is exactly the previous behaviour. Above 1080p30 the settings show a hint (more than Teams sends; viewers may get a choppier picture, or none).
- **What the MP does with more (live, alone, 3 runs):** it **does not clamp or reject**: at 2560×1440 and 4096×2304 the stream was accepted for the whole share, TWCC feedback kept coming and the estimate rose to 6.2 Mbit/s (1440p) and 9.5 Mbit/s (4K), well above the answer's `b=AS:2400`; RR 0 lost, RTT 10–15 ms, 5 PLI/FIR at the start only (as at 1080p), no REMB. The answer's fmtp still says `max-fs=3600;max-fps=3000;max-br=2000`. **Not seen:** more than 30 fps on the wire (the estimate never reached the 60 fps rung: 1440p60 needs about 7.8 Mbit/s), and any receiver's picture (no viewer). The captures have no web-client outbound share with frames to compare.
- **CPU/RAM:** offline (release `share-bench`, `--large --moving` 5K-pixel window at 60 Hz, 60 s of `top`): 1080p30 4.5 % (27 fps, 2.3 Mbit/s), 1440p60 5.6 % (51 fps, 4.8 Mbit/s), 4K60 3.9 % (43 fps, 7.3 Mbit/s: the 5K window draws only that fast), 4K60 static 0.4 %; 12–18 MB. Live, whole probe (SRTP, pacing, Trouter included; `ps` CPU time over 40 s of sharing): **1440p60 12.6 % of a core, 63 MB RSS** (30 fps, 4–5 Mbit/s); **4K60 13.6 %, 59 MB** (20–30 fps, 5.5–8 Mbit/s). M12's 1080p live share was 8.6–9.3 %, 23 MB.

## 16. Video in (2026-11-04)
Code: `crates/teams-media`: `mcp` (data channel framing and handshake, pure), `depacketize` (RFC 6184, pure), `decode` (VideoToolbox), `video` (receive lines, decode thread, latest-frame slots), `speakers` (talking from audio CSRCs); `teams_core::video` (source requests, line assignment, sizes, pure); `app/src/video_tile.rs` (layout, tiles) and `call.rs`; `probe call meetnow --watch`.

**How a client gets someone's video (bundle `calling-pluginless-24b5e59cf0d574dc.js`, verified live):**
- Nothing is pushed. The receiver sends a **source request** per receive line: "send roster source `sourceId` on my line whose answer `x-source-streamid` is `streamMsid`, at most this size". `sourceId: -1` stops the line. A share is requested the same way, on mid 11, with the sharer's `applicationsharing-video` `sourceId`.
- Roster `sourceId`s are **per endpoint** (each endpoint gets its own block from the MP, e.g. 201–213, 414–426, 840–852): `audio`, `video` (camera), `applicationsharing-video`, `data`. A stream is available when its `direction` is `sendrecv` or `sendonly`.
- Cameras take the first free main-video receive line (the web client's `getAvailableStream`: first transceiver of the modality with no msi); we use mids 2–10, nine at most. Mid 1 is our camera send.
- Size is in H.264 macroblocks: `fmtParams:[{"max-fs":<w/16·h/16>,"max-mbps":<max-fs·fps rounded up to 2812, 4218, 8437, 16875, 33750, 67500, 108000, 135000, 198000, 244800, 270000, 352500, 520000>,"max-fps":<fps·100>,"profile-level-id":"64001f"}]`. Ladder: 180p 240, 240p 405, 360p 920, 540p 2040, 720p 3600, 1080p 8160. Web client limits by tile count: 1 → 1080p, 2 → 720p, 3 → 540p, more → 360p; sharing 8160 at 15 fps (`max-mbps` 135000). A resized tile re-sends the request with the same source.
- **Transport: MCP on the data channel, not HTTP.** The web client queues every request until the MCP handshake allows `sr`, and uses the HTTP form only if the handshake fails. Live: the HTTP forms (`POST callAcceptance.links.applyChannelParameters` `{applyChannelParameters{multiChannelParameter{mids:["11"], mediaParameter:"{\"controlVideoStreaming\":{…}}"}}}`, and the legacy `POST callAcceptance.links.controlVideoStreaming` `{controlVideoStreaming{sequenceNumber, globalTimeStamp, controlInfo:[{control:"start", sourceId, streamMsid, fmtParams:"max-fs=…"}]}}`) both answer 2xx with an empty body, **and the MP sends nothing**. We keep the first one as a fallback only.
- `sequenceNumber` is one counter for every `applyChannelParameters` media parameter of the call (also the camera's `maxVideoSendCapabilities.sequence-number`): `teams_core::video::next_sequence`.

**MCP (verified live):**
- One in-band (DCEP) SCTP channel `main-channel`, ordered and reliable. We are the DTLS client, hence the SCTP client (even stream ids). str0m: `start_sctp(true)` + `create_data_channel` through the Direct API; the answer has no `a=sctp-port`, port 5000 works.
- Frame: `10 0f 92 <u16 seq> 00 <u32 our data sourceId> 01 ff ff ff fc 01 <JSON array>`: header length 15, dataId 18 with the start bit, a sequence per dataId from 0, no fragmentation, our `data` sourceId (= the answer's mid 12 `x-source-streamid`; `0xFFFFFFFE` before it is known), recipient `0xFFFFFFFC` (the MP).
- We send `[{"type":"syn","client_capabilities":["dsh","bwe","sr","sr_res","heartbeat"]}]` when the channel opens (the production web client sends `["dsh","bwe","sr","ssbwe","leave","vdclc","heartbeat"]`, inferred from its 109-byte first message). The MP answers within ~1.2 s:
  ```
  {"type":"ack","receive_capabilities":["sr","ssbwe","leave","heartbeat"],"send_capabilities":["bwe","dsh","sr_res","heartbeat","vdclc"]}
  ```
  then `{"type":"dsh","history":[<audio sourceIds>]}`, `{"type":"bwe","bw":600000,"video_bw":360000}` about once a second (`video_bw` only while we have a video subscription), `heartbeat`.
- Source request: `[{"type":"sr","controlVideoStreaming":{"sequenceNumber":n,"controlInfo":{"sourceId":212,"streamMsid":<our mid's x-source-streamid>,"fmtParams":[…]}}}]` → `{"type":"sr_res","sequenceNumber":n,"result":"ok"}` (also `duplicate`, `out_of_order`, `applying_error`, `parsing_error`). `sr_res` comes only because we offer `sr_res`; the web client doesn't.
- `vdclc` (MP → sender: what to send, `{sourceId, fmtParamsList:["max-fs=…;…"]}`) and `ssbwe` (sender's bandwidth per stream) belong to the send side (camera, share).
- Heartbeats `[{"type":"heartbeat","state":0}]` every second once agreed.

**What arrives (verified live, our own share A → our own endpoint B in the dev meeting):**
- The MP sends the requested source on the receive line's `ssrc-group:FID` main SSRC (RTX on the second), **with the payload types of our offer**, not of its answer: H.264 PT 102 (`64001f`), RTX 103, although the answer says 107/99. str0m drops unknown PTs, so 102/103, 108/106 and 116/117 are registered.
- **The RTP CSRC is the source's roster `sourceId`** (212 for A's share), for video as for audio. The MP's audio has one SSRC and lists the talking sources as CSRCs (the web client's active speaker): our talking rings.
- Video is forwarded **only within the MP's downlink video budget** (`bwe.video_bw`, 360 kbit/s at the start): a static share (~70 kbit/s, 1 s repeats) arrived, a moving one at 1–2 Mbit/s did not in a 20 s call. First packets came 5–10 s after the request (before the fix below, the first keyframe was lost and the MP's next one waited for our PLI).
- A share from our **own other device** is forwarded: the web client subscribes to it too (`processCompanionStreams`, `isSelfScreenShare`).
- The MP mixes nothing for video: no transcoding, the sender's resolution (1640×1080 here) arrives as is.
- str0m NACKs on its own (receive streams with RTX); we enable transport-cc feedback (`enable_twcc_feedback`) as a browser does, so the MP can estimate our downlink.

**Pipeline:**
- **Depacketize** (`depacketize`): packets by extended sequence number (str0m unwraps RTX onto the main numbers), single NAL / STAP-A / FU-A into access units at the marker; a gap waits 150 ms for a repair, then the access unit is dropped, a PLI is sent and nothing is decoded until the next IDR. A start mid-stream also waits for an IDR.
- **Decode** (`decode`): one VideoToolbox session per line, made from the SPS/PPS and made again when they change (resolution change); synchronous decode on one decode thread. Output is IOSurface-backed **full-range NV12**, the format gpui's `surface()` element samples with Metal: no copy and no CPU conversion between the decoder and the screen. (gpui's shader uses BT.601 full-range coefficients; senders use BT.709, a slight hue shift.)
- **No queues:** the decode queue holds 4 access units for all lines; when full, the line starts over at the next keyframe (PLI). Each line keeps only its latest frame; the UI is woken once per frame at most (a dirty flag), so a slow UI drops frames instead of piling them up.
- **Only what is shown is decoded:** the call screen tells the decoder which lines it draws; hidden lines (and every line while the call screen is minimized) are depacketized and dropped; showing them again starts at a keyframe.

**Verified live (2026-11-04, alone with our own endpoints and camout's synthetic camera in the dev meeting):**
- Remote share (probe A, synthetic window, static): decoded 1640×1080, the right picture (luma dump), CSRC 212 = A's share `sourceId`, every access unit decoded.
- Remote camera (camout's synthetic camera, probe B `--watch`): `sr` at 720p → decoded 640×360, then **1280×720 mid-stream** (new SPS → new decoder session), 775 frames in ~40 s (~19–20 fps), 0 lost, 0 PLI; the camera off in the roster → `sr` −1 → `sr_res ok`.
- App (debug build, `PARLEY_DEBUG_OPEN=call:dev`): share on the stage with the camera in the strip (camera re-requested at 180p: 320×180 arrives), share stop → gallery, camera re-requested at 360p; 0 loss on both lines.
- **CPU/RAM:** probe B (debug, unoptimized, whole process incl. Trouter/TLS/SRTP), one 720p camera at ~20 fps: 3.58 s user + 0.77 s sys over 55.5 s = **7.8 % of one core, 39 MB max RSS**. The app (debug) while showing a 1640×1080 share + a 180p camera: 30–58 % of a core, 271–278 MB RSS (the whole app; the window is re-rendered for every decoded frame, see progress.md). A release build was not measured (a rebuilt release binary stops on a Keychain prompt).
- **Not yet seen:** a moving share at 1–2 Mbit/s forwarded (the MP's downlink budget starts at 360 kbit/s video); the official client as the remote (Boss's check); packet loss in practice (none occurred; the loss path is unit-tested).
- **Talking rings:** the MP lists every source that sends audio packets as a CSRC, including continuous silence or a test tone, so with our test endpoints every tile rang. Fixed in §18: the ring follows the MP's dominant speaker (MCP `dsh`).

**Call screen** (layout as of §18): a gallery of 16:9 tiles (Teams' grid), camera picture cropped to fill, avatar otherwise, name, mute and talking ring on every tile; our own camera floats in the corner. Our other devices in the call get their own tile ("(other device)"). Someone sharing: the share on the main stage fitted at its aspect ratio ("X is presenting"), the first cameras that fit in a strip below (180p each). Subscriptions follow the layout: joins, leaves, camera or share start/stop and window size changes re-send only what changed.

## 17. Camera out (2026-11-04)
Code: `crates/teams-media`: `camera` (pure: layer requests, rate, preview, synthetic pattern), `webcam` (macOS: AVFoundation or the synthetic source, VideoToolbox), the media thread sends mid 1; `calling::Call::start_camera`/`stop_camera`, `calling::control_video_streaming`; the app's Camera button and self-preview (`app/src/self_view.rs`, `call.rs`), Settings → Devices → Camera; `probe call meetnow --camera N` (synthetic only). (videoin's receive side is §16.)

**Signaling (capture a, reinviteless):** `applyChannelParameters` `maxVideoSendCapabilities` on mid 1 (the web client says 1280×1280, 30 fps, 3 streams, 3 layers; we say 1 stream, 1 layer), then `updateMediaDescriptions` mid 1 `sendrecv` + `main-video`, tag `<participantId>;v_<N>` (N counts camera-ons). Off: mid 1 `recvonly`, same tag. Camera and sharing are one description list, so each request carries the current state of both mids 1 and 11. `requestId` continues across both. The web client's `sequence-number` is one counter for all its `applyChannelParameters` media parameters (videoin's `teams_core::video::next_sequence`); we count per call in `Call` until the merge.

**How the official client sends (capture d rtcstats):** `getUserMedia` exactly 1280×720 at 15–30 fps; mid 1 has 3 simulcast encodings (`rid` 1–3, random SSRCs that are *not* in the offer's 100-SSRC `x-ssrc-range`; the offer carries only `a=ssrc:<range start> fake_attribute:fake_value`). **Alone in the meeting it encoded 0 frames**: all encodings stay `active:false` until the MP asks. So the MP tells layers apart by MID + RID, and only wants video someone watches.

**What the MP does (live):**
1. Without a viewer: nothing. No PLI/FIR, no request, no forwarding. Boss's official client, in the meeting, showed no camera at all (no tile, no icon) across 3 on/off cycles, and our roster entry was the same shape as the web client's (`video`, `main-video`, `sendrecv`).
2. With a viewer subscribed (videoin's probe or app, MCP `sr` for our roster `sourceId`), the MP POSTs `call/controlVideoStreaming` to us (we have no data channel; with one it would come as MCP `vdclc`): `KeyFrame=1;max-br=397;max-fps=3000.000000;max-fs=920;rid=1;ssrc=<our SSRC>;…`, about 1 s after the subscription, plus PLI/FIR, and a new request whenever the viewer's tile changes (180p 7.5 fps in a strip next to a share, 360p for two tiles, 720p for one large tile).
3. While we sent 1280×720 against `max-fs=920`, the viewer received nothing. Once we encoded at the requested size, videoin's probe decoded our camera (640×360, then 1280×720), 775 frames in 40 s, 0 lost; its app showed us in the strip (320×180) and the gallery (640×360).
4. `max-br` is in units of 1200 bit/s (the web client's `maxBr*1200`), `max-fps` in hundredths and sometimes decimal (`3000.000000`). `max-fs` is in 16×16 macroblocks: 240 = 320×180, 920 = 640×360, 2040 = 960×540, 3600 = 1280×720.
5. The MP sent no RTCP receiver reports for our camera SSRC once the offer stopped announcing it (cname/FID on mid 1 → RR; the browser's placeholder line → no RR), even while it forwarded. Delivery is checked on the viewer.

**Our implementation:** one layer, RID `"1"` (str0m `declare_stream_tx(…, Some(rid))`, extmaps 10 `rtp-stream-id` and 11 `repaired-rtp-stream-id` on every video line of the offer), SSRC = the start of mid 1's range, RTX = start + 50 (like the MP numbers its own). The capture runs while the camera is on (preview), but **nothing is encoded until the first request**. Then the size is the largest ladder step that fits `max-fs` with the camera's aspect ratio (VideoToolbox scales; a size change makes a new session, which starts with a keyframe), the frame rate is min(`max-fps`, 30, 15 below 300 kbit/s), and the bitrate is 85 % of min(TWCC, REMB), capped by `max-br` and 2 Mbit/s. Keyframes on PLI/FIR and `KeyFrame=1`, at most every 500 ms. One `share::RtpClock` for mid 1 for the whole call, so the 2nd and 3rd camera-on continue the numbering (verified: 3 cycles, the MP's RR followed with 0 lost in the runs where it reported).

**Capture:** AVFoundation `AVCaptureSession` (since §18: the camera's best format up to 1080p30, full-range NV12 `420f`; before, preset 1280×720 `420v`; late frames discarded); the device from Settings (uniqueID) or the default. Off = the session is stopped and dropped (synchronous `stopRunning`), so the camera's light goes out and no frames arrive; leave, window close, quit and SIGTERM all stop the media thread, which drops the capture. Permission: `AVCaptureDevice` authorization, asking once (60 s wait); the `.app` has `NSCameraUsageDescription`. `PARLEY_DEBUG_CAMERA=synthetic` swaps in a 30 fps colour-bar pattern with a moving box (the probe always uses it).

**Self-preview:** (before §18) every ~66 ms the capture wrote a 320×180 BGRA copy, mirrored, into a slot the call screen polled, a new gpui `RenderImage` each time. Since §18 it is the full capture, mirrored, in an IOSurface.

**After the merge with video in (2026-11-04 18:08 UTC, our app sending, our `probe --watch` viewing):** the app now opens the data channel (MCP ack: the MP *sends* `vdclc`), but our `syn` does not list `vdclc`, so the MP keeps sending the camera requests over the `call/controlVideoStreaming` callback (360p, then 720p, `max-br` up to 1106). The viewer decoded 1280×720 at about 27 fps, 898 frames, 0 lost; the frame's luma ran 255 → 0 across the bars, so the stream is not mirrored (only the self-preview is).

**Not done / open:** simulcast (we send one layer, so a 720p viewer and a 180p viewer both get the size of the largest request; the MP may then drop it for the small one; `max-streams 1` is what we announce); taking requests as MCP `vdclc` (the data channel exists now; adding `vdclc` to our `syn` would move them there, untested); `presence` while the camera is on; Linux/Windows capture. Real webcam: tried once in the app (FaceTime HD Camera opened, on 9 s, off, left), with no viewer, so nothing encoded; Boss to check the picture and the light.

## 18. Video polish (2026-11-04)
Code: `app/src/video_stage.rs` (the stage as its own view), `video_tile.rs` (grid maths), `call.rs` (`Part`: cached top bar and participants list); `teams_media::speakers` + `mcp` (`dsh`). Camera quality and the share bandwidth: see the items below marked (helper).

**Layout (Boss's shot: two stacked full-width tiles ran over the call bar and under the status bar).** The old code sized the grid from the window minus guessed bars and let flex-wrap place the tiles, so a stage shorter than the guess overflowed. Now the stage measures itself (a `canvas` in the stage reports its bounds; a new size, e.g. a window resize, lays it out again on the next frame) and places every tile absolutely inside its padding, clipped:
- Teams' grid: `cols = ⌈√n⌉`, `rows = ⌈n/cols⌉` (2 side by side, 3–4 as 2 × 2, 5–6 as 3 × 2, 7–9 as 3 × 3, …), each tile the largest 16:9 in its cell, the grid centred, a short last row centred (`video_tile::layout`, `gallery_rects`; unit-tested: every rect inside the stage, none overlapping, 16:9, for 1–12 tiles at five window shapes).
- Our own tile floats in the bottom right corner (a fifth of the stage's width, 160–280 pt, `self_rect`), over the gallery or over the share's corner, as in Teams; alone in the call, we are the one gallery tile. The share layout keeps the strip of other cameras under the share.
- Subscriptions are sized from the measured tiles (so the floating self view frees a gallery slot: one remote camera alone is one big tile, asked for at up to 1080p).
- Verified in the app (debug, private instance, dev meeting): 1 remote camera = one big tile + our floating camera; 2 = side by side, vertically centred; a remote share = share on the stage, cameras in the strip, ours floating at the share's corner; nothing over the call bar or the status bar.

**CPU (every decoded frame re-rendered the whole window).** In this gpui a `notify()` re-renders the notified view *and all its ancestors*; only *cached* sibling views (`Entity::cached(style)`) are reused. So isolating the tiles alone doesn't help; the call screen's other parts must be cached:
- `VideoStage` (a view) holds the frames, the self-preview, the measured size and the subscriptions; `CallUpdate::Frames` and new preview frames notify only it (not `CallView`, whose observers include the shell).
- The top bar and the participants list are `Part` views: `CallView` draws them (same code, same listeners) but they are cached at a fixed style and redraw only when `CallView` notifies (state changes, the 1 s timer), never for a frame.
- Per video frame the window now re-renders the shell's frame (search bar, status bar), `CallView`'s thin skeleton and the stage; layout and paint of the cached parts are reused.
- Measured (release builds of HEAD and this branch, teams-core with debug assertions for the dev Keychain; private app instance in front, joined with `PARLEY_DEBUG_CAMERA=synthetic PARLEY_DEBUG_CAMERA_ON=1`, plus our release probe sending a synthetic camera; `ps` CPU time over 20 s, `sample` 5 s): the first HEAD run gave **20.2 %** of a core with the main thread busy 446 of 2294 samples (`Window::draw` 336). Back to back later, under the same load: HEAD **29.6 %** (`Window::draw` 61), this branch **31.2 %** (`Window::draw` 39–51) while decoding **1280×720** instead of 960×540 (one remote camera is now one big tile, so we ask for more). The whole-process numbers are noisy (other builds and agents ran on the machine) and dominated by the media thread (send and receive, ~10–12 % of a core) and the display link; the window's own drawing is now ~2 % of a core. Later runs did not reproduce the first run's heavy redraw, so the saving is shown by the profile, not the total.

**Talking rings (MCP `dsh`, verified live).** The MP's audio CSRCs list every source that sends packets; our endpoints send continuous silence or a tone, so every tile rang. The MP also sends, over MCP (we offer `dsh`), its **dominant speaker history**, newest first, whenever it changes: `{"type":"dsh","history":[840,201]}` (roster audio `sourceId`s). It is the MP's own voice detection: in every run the endpoint sending a tone went first, ahead of the silent ones (app tone → `[840,201]`, `[627,201]`; app silent + probe tone → `[1266,840]`). The web client uses both (`onActiveSpeakersChanged` from `getContributingSources()`, `onDominantSpeakersChanged` from the MP's `dsh`, switching off its own client-side DSH strategy once the MP's arrives). We ring a remote tile when its source is **the newest dominant speaker and still in the CSRCs** (heard in the last 400 ms), so the ring follows the talker and goes when a real client stops sending in silence (DTX; the web client forces `usedtx=1`). Without `dsh` (no MCP) every CSRC counts, as before. Our own ring is local voice activity. Verified in the app: app tone + silent probes → only our ring; app silent + probe tone → only the probe's tile and its list entry ring. **Not seen yet:** two real talkers, and whether the MP keeps DTX'd silent clients out of the CSRCs.

**Camera quality (helper, live with the real FaceTime HD camera, `probe --watch` as viewer).**
- Capture: the largest format up to 1920×1080 that does 30 fps (`camera::pick_format`, unit-tested), `activeVideoMinFrameDuration` 1/30 only when one of the format's ranges allows it (AVFoundation throws otherwise), the longest duration left to the camera (a dark room slows down rather than darkens). Live: FaceTime HD 1920×1080 at 30 fps (before: the 1280×720 preset). Output full-range `420f`, which the encoder takes as is and gpui draws. The synthetic source stays 1280×720 `420v` (its preview looks slightly flat).
- Self view: the capture writes a mirrored full-size copy into an IOSurface from a `CVPixelBufferPool` (vImage `HorizontalReflect_Planar8` on luma, `_Planar16U` on CbCr so Cb/Cr stay paired; unit-tested), only when the UI took the previous one; the stage polls every 33 ms and draws it with `surface()` like a received frame (`SelfView::frame()`): no atlas upload, no BGRA conversion. Before: 320×180 stretched ~4× into the tile, which is why Boss's self view looked soft and pixelated. The sent stream is the camera's own buffer, unmirrored.
- Profile: the MP answers our video lines with `profile-level-id=42C02A` (Constrained Baseline 4.2, also in capture d's rtcstats), so High is not negotiated and we stay on Constrained Baseline. `maxVideoSendCapabilities` matches the official client (1280×1280, 30 fps) except `max-streams`/`max-layers` 1 (it says 3). Keyframes only on PLI/FIR/`KeyFrame=1` (`MaxKeyFrameIntervalDuration` 120 s is a safety net).
- What the MP asks and what we encode (new info log `camera: encoding WxH H.264 Constrained Baseline at F fps, B kbit/s`): one 720p viewer → first `max-fs=920`, `max-br` 360–378 (432–454 kbit/s): 640×360 at 30 fps, 453 kbit/s; ~3 s later `max-fs=3600`, `max-br` 910 → 1161 → 1482 (1.09 → 1.78 Mbit/s): 1280×720 at 30 fps, 874 → 1393 → 2000 kbit/s (capped by `max-br`, TWCC and our 2 Mbit/s). With three tiles on the viewer, 540p at `max-br=646`.
- Objective check: before and after, the viewer decoded 1280×720 at ~27–29 fps, 0 lost, 0 PLI (after: ~15 % more packets). Mean |Laplacian| of decoded 720p frames 0.89/0.90 before, 0.89/0.88 after: **no measurable difference** on that scene (a plain ceiling); the remote picture is not proven sharper, a detailed scene is needed. The self view is clearly sharper (the full capture instead of 320×180). Real-camera frames stay in `target/tmp/cam-{before,after}/` (gitignored).

**Moving shares (helper, live, probe A sharing a moving 1640×1080 window, probe B `--watch`).**
- The receive side is not what limits it: the web client sends nothing to raise its budget (in the bundle `bwe` is MP → client only, where `bw / 180000` picks how many tiles to show and `bw` seeds the next call's `sendSideBWSeed`, capped at 1.5 Mbit/s; `video_bw` is ignored; `ssbwe` `{"type":"ssbwe","BwMessage":[{"streamMsid","bw"}]}` is the *sender's* per-stream uplink; `sr` carries no bitrate). B's `bwe.bw` starts at our 600000 seed (`video_bw` 360000) and rises fast **once video is forwarded**: 600 k → 7.8 M and → 12.5 M within 60 s for a share; it stays ~553 k without forwarding. `bwe` is now logged at info when it changes.
- **The sender was the problem:** the MP sends `call/controlVideoStreaming` for our *share* `sourceId` too (`max-br=343;max-fps=1500;max-fs=8160;…`, no `ssrc`/`rid`), and we passed every request to the camera, so the share kept sending 1.5–2.3 Mbit/s against `max-br` 291–378 and B got nothing. Now `Running::video_request(source, layers)` routes by `sourceId` (mid 11's `x-source-streamid` → the share adapter: `max-br`, `max-fps`, `KeyFrame=1`; `max-fs` can't be applied to a running share and is logged).
- Also: the share starts at ≤ 150 kbit/s until the first request (`share::FIRST_CAP`), runs at half of `max-br` (which is ~25 % above the viewer's budget: 378 × 1200 for `video_bw` 360000), and a forced keyframe that VideoToolbox's rate control drops is forced again on the next frame (16 such drops in one 80 s run, never re-asked by the MP).
- Result: **3 of ~11 runs** came through: 1640×1080 at ~10 fps, ~1.9 Mbit/s, 0 lost, the MP raising our `max-br` 378 → 748 → 1666 → 2414 → 3236. By setting: 0.6–1 × `max-br` 0 of 6; 0.3–0.5 × 3 of 7; 0.25 × once, failed. Failure signature: exactly one request (`max-br=378;max-fps=1500;…`, no `ssrc=`/`sequence-number=`) then nothing. Success: requests with `KeyFrame=0;…;max-fps=375.000000;…;sequence-number=N;ssrc=<our share SSRC>` and a ramp. The path is chosen before we answer the first request; bitrate alone and subscription timing don't explain it. **Open**, untested ideas: `vdclc` in our `syn` (requests over the data channel, like the web client); `ssbwe` for mid 11; a smaller share (1640×1080 at 150–450 kbit/s makes VideoToolbox drop ~75 % of frames); phantom loss in str0m's TWCC on the viewer. Not checked with the app as the sharer, nor with the official client as the viewer.

## 19. Video CPU, moving shares, camera rates (2026-11-04)
Code: `teams_media` media loop (`recv`, `share::FrameTx`/`Waker`), `app/src/video_stage.rs` (one redraw tick), `share::Adapter` (no RTP before the MP asks), `mcp` (`vdclc`), `camera::bitrate_ceiling`, `screen::Source::synthetic` (`probe call meetnow --share synthetic`).

**Where the CPU goes** (release build with symbols, private app instance in the dev meeting, our synthetic camera on, our probe sending a synthetic 720p camera and watching ours; per-thread CPU from `proc_pidinfo`, `sample` 5 s; the Mac was loaded by other agents' builds, load average 5–17):
- *Media thread* (str0m, SRTP, depacketize, our packetizing, Opus): ~5–7 % of a core before. It woke **every 5 ms** while any video was sent (to look for encoded frames on a channel) and called `setsockopt(SO_RCVTIMEO)` on **every** loop turn (83 of ~230 busy samples). Opus encoding is ~2 % of a core on its own, even for silence.
- *Main thread* (gpui): 2.5–9 %, mostly wakeups and Metal/WindowServer traffic per draw (the busy samples in our own code are few). Decoded frames and the self-preview were two unsynchronised 30 fps sources, each asking for a redraw.
- *Capture, scaling, encode:* already zero-copy. AVFoundation hands IOSurface NV12 to `VTCompressionSessionEncodeFrame`; VideoToolbox scales 1080p → the requested size on the hardware scaler (`VTPixelTransferSession` → `IOSurfaceAcceleratorTransformSurface`, the thread only waits) and encodes in `VTEncoderXPCService`, outside our process. The mirrored self-preview (vImage, 1080p) is ~0.1 % (2 samples in 5 s). No CPU pixel conversion remains. A 720p capture format instead of 1080p (so no scaling for a 720p request) was tried once with the real FaceTime camera and was not cheaper (31 % against 17 % for 1080p, single noisy runs); 1080p stays.
- *Decode:* VideoToolbox, ~0.5 %; *GCD workers* (VT callbacks, CMIO, Metal submission): 2–7 %, per frame, not ours to shorten.
- *The synthetic camera* (test only) made a new IOSurface per frame (`CVPixelBufferCreate`, ~3 % of a core): now a pool.

**Changes:**
- The media socket is non-blocking and the loop waits in `poll(2)` (`recv`): no `setsockopt` per turn. Encoders wake the loop with an empty datagram from a socket of ours (`share::FrameTx`; the loop drops it by its source address), so the 5 ms polling is gone. Stats count the loop's `wakeups`.
- The call stage redraws on one 33 ms tick for decoded frames and the self-preview together (`VideoStage`), at most 30 draws a second.
- Synthetic camera: a `CVPixelBufferPool`.

**Measured** (same scenario; the time-based numbers are unreliable on a loaded Mac with P and E cores, so the totals are backed by instructions retired, energy and `sample` counts):
| | before | after |
|---|---|---|
| whole process, display awake, real-audio scenario (3 interleaved runs each) | 18.9 / 17.2 / 20.8 % | 13.4 / 20.6 / 19.8 % |
| media thread busy samples (5 s `sample`, same runs) | 187 / 345 / 261 | 136 / 163 / 169 |
| display asleep (window not drawn, so sending only), silent audio (2 runs each) | 14.6 / 16.9 % | 14.0 / 15.2 % |
| — instructions retired | 209 / 209 M/s | 160 / 160 M/s (−23 %) |
| — process wakeups | 376 / 369 /s | 308 / 309 /s |
| — billed energy | 9.8 / 10.1 mW | 6.1 / 6.3 mW (−38 %) |
| — media thread busy samples | 415 / 449 | 222 / 240 (−47 %) |
| audio-only call (app, silent audio, display asleep) | 7.8 %, 106 M instr/s | 8.1 %, 108 M instr/s (no regression) |

The target (well under 15 % for one remote 720p camera plus ours) is reached in quiet runs (13.4 %) but not reliably shown: on this loaded Mac the run-to-run spread (±4 points) is larger than the gain. The official client was not in the call (night, Boss away); the number measured earlier for it on this Mac is 50 %+ (progress.md snapshot). **Next for CPU:** ~~skip the Opus encoder for muted frames~~ (done, §24); per-turn str0m `poll_output` costs (~540 k instructions per wakeup in an audio-only call, 13 m-lines); the GCD/Metal per-frame overhead.

**Moving shares** (the §18 open item):
- What the web client does (bundle `calling-pluginless-24b5e59cf0d574dc.js`): its share encoding stays `active:false` (0 bytes) until the MP's first request (capture d: alone, mid 11 sent nothing), then sets `maxBitrate = max-br × 1200` (the full value), `maxFramerate = max-fps / 100`, and scales to `max-fs`. It sends no reply to a request. `vdclc` (`{"type":"vdclc","sourceId":N,"fmtParamsList":["…"]}`) is the HTTP callback's shape over MCP; `ssbwe` reports `min(availableOutgoingBitrate, …)` per sending stream, ~1/s.
- We sent from the start (≤ 150 kbit/s, VideoToolbox dropping ~75 % of 1640×1080 frames) and at **half** of `max-br`. Now nothing is sent on mid 11 until the MP's first request (frames are encoded at the floor and dropped: `ShareStats::unasked`), the stream starts with a keyframe, and `max-br` is used in full.
- **Result: 10 of 10 runs forwarded** (probe A sharing, probe B `--watch`, dev meeting, 70 s calls): 295–582 frames of 1640×1080 decoded per run (~6–10 fps), 0 lost, 0 PLI; the MP raised `max-br` 360 → 3081–3236 in every run and A sent 10.0–14.3 MB in ~52 s (1.5–2.2 Mbit/s). Run 1 used the moving test window (SCK); runs 2–10 used the new **synthetic share** (`--share synthetic`: a still picture with a band of noise scrolling 8 rows a frame), because the Mac's screen was locked and asleep for the rest of the night, so SCK delivered no frames.
- **The cause is not proven.** A control with the old behaviour (pre-request sending at ≤ 150 kbit/s, half `max-br`) and the synthetic source was forwarded too, 6 of 6 (the MP ramped the same way), only with fewer, larger frames (103–127 decoded, 4–5 keyframes, ~360 frames dropped by the encoder against 122–210 now). And 8 of the 10 successful runs started with exactly the request that §18 called the failure signature (no `ssrc=`, no `sequence-number=`). So tonight the MP forwarded both; the 3/11 failures came from the SCK window in the afternoon, which could not be re-run. Still to do (needs an unlocked screen): the old and new code with the SCK moving window, 10 runs each.
- `vdclc` is now in our `syn` and handled like the HTTP callback (`Mcp::take_requests` → the same routing). Live, the MP still sent the share's requests over HTTP even to a sender with a data channel (its `ack` was unchanged), so the MCP path is unit-tested only. `ssbwe` is not sent.

**Camera rates (measured against the bundle; capture d has no camera numbers: the official client encoded 0 frames alone):** the MP answers `profile-level-id=42C02A` (Constrained Baseline), and we encode Constrained Baseline, real-time, no frame reordering, low-latency rate control, keyframes only on PLI/FIR/`KeyFrame=1` (like the web client, which has no periodic keyframe), frame rate `max-fps`. The bitrate is now also capped by the web client's ladder for the size (`camera::bitrate_ceiling`: 720p 2.5 Mbit/s, 540p 1.125, 360p 575 kbit/s, 240p 500, 180p 175), under the MP's `max-br`; the ceiling went from 2 to 2.5 Mbit/s. In practice `max-br` decides (one 720p viewer: 1.1–1.8 Mbit/s).

## 20. The meeting lobby (2026-11-05)
Code: `crates/teams-core/src/calling.rs` (`admit_body`, `admit_all_body`, `lobby`, `self_in_lobby`, `end_reason`, `Acceptance::lobby`, `CallEvent::Admitted`), the call runner in `app/src/backend.rs` (`CallCmd::Admit`, `CallUpdate::{Lobby, AdmitError}`) and the call screen (`app/src/call.rs`). Source: the web bundle `calling-pluginless-24b5e59cf0d574dc.js` (refetched 2026-11-05, runtime `56bf34a25a33603f`): builders `AV` (admit) and `GV` (admitAll), handlers `fromRosterEndpoints`, `applyLobbyStateIfNeeded`, `updateLocalParticipant`, `handleAdmitAllStatus`, `internalHandleAdmitParticipant{Success,Failure}`; the strings from `calling-locale-en-us`. **No capture has lobby traffic**, so the shapes below are from the bundle only (unit-tested on payloads built from it), except where marked live.

**Who waits (both sides).** A `rosterUpdate` participant whose endpoint has a `lobby` object (`{mediaStreams}`) instead of `call` waits in the lobby (`fromRosterEndpoints`: `isLobby = !!endpoint.lobby`). When it is let in, the same endpoint comes back with `call`. `rosterUpdate.participantCounts.lobbyParticipants` counts them (live: `0` in the dev meeting). A participant with neither `call` nor `lobby` has left (§6d).

**Organiser side.**
- The conversation's `links.admit` and `links.admitAll` (live: present in every `conversationUpdate` of the dev meeting, where we are `meetingRole: organizer`, `role: admin`). `meetingDetails.meetingCapability.usersCanAdmitFromLobby` says who may admit (live: `OrganizersAndPresentersOnly`); `disableLobby: false`.
- Admit some: `POST links.admit` `{participants{from:<me>, to:[{id, displayName}]}, links{admitFailure:<cb>/conversation/admitParticipantFailure/, admitSuccess:<cb>/conversation/admitParticipantSuccess/}, debugContent{causeId}}`.
- Admit all: `POST links.admitAll` `{participants{from:<me>}, links{admitAllStatus:<cb>/conversation/admitAllStatus/}, operationId:<uuid>, debugContent{causeId:<operationId>}}`.
- Callbacks: `admitParticipantSuccess` `{participants:[<mri>…]}`; `admitParticipantFailure` `{participants:{<mri>:{code, subCode, phrase}}}`; `admitAllStatus` `{transactionResponse:{operationId, result:{code, subCode, resultCategories}, additionalDetail}}`, success when `code` is 0 or 2xx. The admitted people then move from `lobby` to `call` in the roster.
- Teams' cues: "{name} is waiting in the lobby" / "N others are waiting in the lobby", "View Lobby", "Admit", "Admit all", "Waiting in lobby". Ours: a banner over the stage ("{name} is waiting in the lobby" or "N people waiting in the lobby", View hides it until someone else arrives), a "Waiting in lobby (N)" section on top of the participants list with Admit per person and Admit all (one person: the plain admit), and the system alert sound (`NSBeep`) whenever the lobby count grows. Deny is not implemented (the web client's deny is `removeParticipant` on a lobby participant; not read further).

**Attendee side.**
- `call/acceptance` with `callAcceptance.controllerName: "lobby"` means we are in the lobby (`applyLobbyStateIfNeeded`; live, the dev meeting as organiser: no lobby). Media still connects on that acceptance (the answer is in it). Our endpoint is then in the roster with `lobby`; admission flips it to `call` (`updateLocalParticipant` logs `IN_LOBBY` → `CONNECTED`). Our call screen shows "Waiting for someone to let you in" / "Hi, {name}. Someone will let you in shortly." with Leave, and the timer starts when we are let in.
- Rejected: `call/end` with `subCode` 5854 `DeniedInLobby` ("Sorry, but you were denied access to the meeting."), 5855 `TimedOutInLobby` ("Sorry, no one has responded to your request to join. Please try again."), 5807 `MaxLobbyParticipantLimitReached` ("The meeting lobby is full right now. Please try again in a few minutes."). The `code` that goes with them is not known; `end_reason` keys on `subCode` only. Other lobby-related sub-codes in the bundle: 5723 `AnonymousJoinDisabledByPolicy`, 5724 `B2bJoinDisabledByPolicy`.

**Not verified live:** anyone in the lobby. The dev meeting lets Boss's org straight in, and testing would need a second identity (an anonymous join, which we don't have) or a change of meeting options, both off limits without asking. Live (2026-11-05, `probe call meetnow 20` and `10`, dev meeting, alone, left with code 0): `controllerName` was not `lobby`, the admit links and `lobbyParticipants: 0` are as above.

## 21. Pre-join screen and joining muted (2026-11-05)
Code: `app/src/prejoin.rs`, `teams_media::audio::LevelMeter`, `Backend::start_call(…, muted, …)`.
- Join opens the pre-join screen: camera preview (the call's capture, preview only, nothing encoded), mic switch + level meter (plain cpal, never "Microsoft Teams Audio"), the device dropdowns and audio processing switches (the saved settings). Its camera and mic close before the call opens its own.
- **Joining muted:** the media's mute is set right after it starts (silence from the first frame), and the post-join `updateEndpointState` (§5) carries `state{isMuted:true}` instead of no state. Verified alone in the dev meeting: the request succeeds; whether other clients see us muted was not checked (no second client). The web client's own join-muted sequence was not looked up in the captures.
- **Joining with the camera:** the usual camera-on (§17) once media is connected.

## 22. Raise hand, reactions, meeting chat in the call (2026-11-05)
Code: `calling` (`raise_hand_body`, `remove_state_body`, `reaction_body`, `Participant::hand`, `parse_reactions`, `CallEvent::Reactions`, `Call::{raise_hand, lower_hand, react}`), `app/src/call/hands.rs`, `app/src/call/chat.rs`, `probe call meetnow --hand-react`.

**On the wire** (bodies from capture a, incoming shapes from the capture d netlog's Trouter frames; confirmed live by our probe and the app):
- Raise / lower: `publishState` / `removeState` (§5f). The state is the **user's**: `rosterUpdate` carries `publishedStates` on the participant, beside `endpoints`, so a hand raised from any of our devices is on our tile. Live: two of our endpoints raised (two stateIds), one `removeState` cleared the user's hand, so a user has one hand.
- `typeRank` (capture d 33233, capture a 35845, live 5476) grows with raising time; the app lists hands by it ("N raised hands", People panel).
- Reactions: `sendMessage` type `Reaction` with `scope:"all"`; `receiveMessage` echoes to every endpoint, the sender's too (we drop the echo of our own endpoint and float ours at once). Names in Teams' menu: `like`, `heart`, `applause`, `laugh`, `surprised` (the same names as message reactions; only `applause` is in a capture, the others were accepted, 202, and echoed live).
- The meeting chat is the meeting's `19:meeting_…@thread.v2` thread (`MeetingRef.thread_id`, the same as `groupChat.threadId`): the side panel is the normal conversation view (chatsvc send), nothing call-specific.

**Live check** (dev meeting, private debug instance + `probe call meetnow 20 --hand-react` as a second endpoint of our user, < 1 min each, both left): the app's Raise lights "Lower", puts ✋ on our tile, the roster and "1 raised hand: You"; the probe's raise shows the same (it is our user's hand); the probe's like/heart float up its "(other device)" tile; our Like floats up our tile; Chat opens the meeting thread beside the stage with its composer.

## 23. Joining any meeting (2026-11-06)
Code: `calling::meeting_from_join_url`, `app/src/call.rs` (`meeting_join`, `MeetingJoin`), `calendar.rs` (`render_details`), `conversation.rs` (header Join, meeting links in messages), `Shell::join_meeting`.
- **The join link carries the `MeetingRef`:** `https://teams.microsoft.com/l/meetup-join/<thread>/<message id>?context={"Tid":"<tenant>","Oid":"<organizer>"}`. Calendar (`skypeTeamsMeetingUrl`) and CSA (`meetingInformation.meetingJoinUrl`) send it percent-encoded with lowercase escapes (`19%3ameeting_…%40thread.v2/0?context=%7b%22Tid%22%3a…`, teams4/teams5.har); pasted links are often plain. `groupChat.threadId` = the decoded thread, `meetingInfo.{tenantId, organizerId}` = `Tid`/`Oid` (our tenant if `Tid` is missing; no `Oid`: no in-app join). No `meetingData` (code/passcode) is sent for these; the epconv join of the dev meeting works without it, a scheduled meeting's need for it is **not verified**.
- **Routing:** calendar Join, a meeting chat's header Join and a meetup-join link clicked in a message open the pre-join screen (§21) for that meeting. "Join in browser" stays: a secondary button in the calendar, a globe button next to the header's Join. Browser only when no `MeetingRef` can be built: other hosts, no `Oid`, and channel meetings (message id not `0`; `groupChat.messageId` is always `"0"` for now). Everything opened in the browser still passes `is_safe_link`. The dev meeting keeps its own `MeetingRef` (from its file, with code and passcode).
- **Verified (2026-11-06):** unit tests (encoded and plain links, missing `Tid`/`Oid`, channel, foreign host, http, routing). Private debug instance: calendar → a real past meeting → Join opened its pre-join screen, then **Cancel** (no join); its meeting chat header shows Join + "Join in browser". Dev meeting: `PARLEY_DEBUG_OPEN=call:dev` joined alone and left after 60 s. **Not verified:** actually joining a real (non-dev) meeting, by rule; a meetup-join link click in a message (no such message opened).

## 24. Muted: no audio packets (2026-11-06)
Code: `audio::Pipeline::next_packet` (returns no packet while muted), `AudioRtp` in `crates/teams-media/src/lib.rs`.
- Boss: "don't send audio packets while we are muted to save CPU and bandwith". Muted, the mic is still drained every 20 ms (no stale audio on unmute) but not denoised, not encoded and not sent. The talking flag drops at once.
- **RTP numbering (`AudioRtp`, unit-tested):** the timestamp advances 960 per 20 ms tick whether a packet goes out or not, so after unmute it matches wall time again; the sequence number counts only sent packets (no false loss); the first packet after a gap carries the marker bit (start of a talkspurt, RFC 3551 §4.1). Opus encoder and RNNoise state are kept across the gap.
- RTCP SR/RR and ICE consent are str0m's and keep running (udp out ≈ 2.6/s while muted).
- **Measured live** (dev meeting, release `probe call meetnow … --tone --mute-for 90`, mute 5 s after acceptance; `--mute-for` mutes the media and posts `updateEndpointState`): before, muted = 50 audio packets/s and 4.0 % of a core for the whole probe; after, **0 audio packets/s** and **0.7 %**. Two of our endpoints (A with the tone muted 90 s, B silent): B decoded A's tone at -23 dBFS, then nothing for 90 s (5 PLC frames, then silence), then -22 dBFS within 5 s of unmute, no FEC/late/overflow; the MP kept A `in call` for the whole mute, the unmute `updateEndpointState` succeeded, both left with `CallEndReasonLocalUserInitiated`. Not checked: an official client as the receiver (by ear), and a real mic with RNNoise on.

## 25. Share takeover (2026-11-06)
Code: `calling::Call::share_taken_over`, `calling::presenter`, `Endpoint::share_request` (crates/teams-core); the backend's roster handling; `CallView::remote_share`; `VideoStage::frame` (app).
- Boss: when a friend shared and he started sharing before the friend stopped, he kept seeing the friend's share frozen. Teams has one presenter: starting a share takes over.
- **What the MP does (live, two probes in the dev meeting, `PROBE_CALL_DUMP`):** B's `updateParticipantProperties` + `updateMediaDescriptions` (mid 11 `sendonly`) → a `rosterUpdate` where **A's** `applicationsharing-video` stream is flipped to `recvonly` by the server (A's `negotiationTag` gone, `serverMuteVersion` 3 → 4, `mdRequestId` still A's last request), then one with B's stream `sendonly`. A gets no other callback; it is up to A to stop. Before the fix, A kept capturing and sending for 30 s with "You're sharing" shown.
- Every media stream in the roster carries `mdRequestId`: the `requestId` of the `updateMediaDescriptions` the MP applied for that endpoint.
- **The web client's rule** (bundle `calling-pluginless`, `checkOwnSharingStreamTakenOverViaRoster` → `declareSharingStolen` → `stopScreenSharing` and event `sharingStolen`): while sharing, our own endpoint's share stream with `mdRequestId` = our last sharing request and no sending direction = taken over. The request id filters out a roster from before our share (right after our POST the roster still shows our stream `recvonly` with the previous id). Ours is the same; every `updateMediaDescriptions` while sharing sends mid 11, so the last one is the sharing one. On it we stop the capture, send the usual stop (mid 11 `recvonly`, so a later camera toggle doesn't re-offer the share) and show "Sharing: someone else started presenting".
- **Stage:** while we present, no remote share is on our stage (`calling::presenter`), whatever the roster still says about the one we took over (Teams shows the presenter the gallery and the red bar). A receive line handed to a new source (presenter A → B on mid 11) no longer shows the previous sender's last frame until the new one's first: a decoded frame counts only if its RTP CSRC is the shown `sourceId`.
- **Verified live (2026-11-06, dev meeting, private debug app instances + probes):** probe A shares, app B shares: B shows the gallery and its red bar, no A frame (it already did before the fix with our own endpoints, so the roster flip alone clears it; the official client as the one taken over was not available). App A shares, probe B shares: A logs `sharing taken over by another presenter` 15 s in, its red bar goes, the strip says someone else started presenting, and B's share is on A's stage (decoded). Evidence: `target/tmp/shots-takeover/` (run1 probes with callback dumps, run3 taker side, run4/run5 taken-over side).
- **Not verified:** the official Teams client on the other side (Boss's case: he took over from a friend's official client), whose roster entries after a takeover may lag; the stage rule covers that while we present.

## 26. Late join to a running share (2026-11-06)
Code: `camera::wants_keyframe` and `Layer::parse` (crates/teams-media), used by the media thread for share requests and by `camera::Adapter::on_request`; `PARLEY_DEBUG_SHARE_NO_REFRESH` (`screen.rs`, test aid).
- Boss (real call, a friend sharing from the official client): joining while the share ran, the stage said "Loading <friend>'s screen…" forever, the friend's camera was fine; a share started after we joined worked. macOS's unified log of those three joins (11:59–12:01): each call created exactly **one** VideoToolbox decompression session (the camera: 585, 121, 85 frames decoded), never one for the share. So no keyframe with SPS/PPS ever reached the share decoder.
- **What the MP does on a late subscription (live, dev meeting, probes):** about 1 s after the new viewer's `sr`, it sends the **sharer** a new `controlVideoStreaming` (here `max-br` 3236 → 378, the late viewer's 360 kbit/s starting budget) **without `KeyFrame`**, and forwards nothing to the new viewer until the sharer's next keyframe. The viewer's own PLI or FIR (we tried both, every 1 s, on the mid 11 SSRC, with nothing received yet) are **not** forwarded: the sharer saw 0 of them.
- **The web client's rule** (bundle `calling-pluginless`, `parseFmtParams` → `shouldGenerateKeyFrame`: `KeyFrame` if present, else `config.webrtcAllowRestoreKeyframe`, which every Chromium/Edge build enforces to `true`; `setCapabilities` → `generateKeyFrameIfNeeded`, skipped when the capabilities equal the last applied): every **changed** request brings a keyframe unless it says `KeyFrame=0`. Ours keyframed only on `KeyFrame=1`, so a late viewer of **our** share (official or ours) got nothing until a quality refresh or a PLI/FIR happened to bring one.
- **Fix:** a request with a layer that has no `KeyFrame` or `KeyFrame=1`, and that differs from the previous one, asks for a keyframe (share and camera; still at most one per 500 ms).
- **Repro and result** (`PARLEY_DEBUG_SHARE_NO_REFRESH=1 probe call meetnow 95 --share "Parley share test"`: keyframes only at the start and on PLI/FIR; an early `--watch` probe; a late `--watch` probe or private app 30 s later): before, the late viewer received **no packet** on mid 11 for 45–50 s, 3 of 3 runs, while the early one decoded; after, the late viewer decoded 1640×1080 within ~7 s (probe) and the private app showed the share. Evidence: `target/tmp/shots-latejoin2/` (run2–4 before, run5–6 after, unified log).
- **Boss's direction not reproduced:** with Boss sharing from the official Mac client in the dev meeting, a private Parley and a probe joining late both decoded within 5–12 s (0 keyframe requests: the official sender keyframes on the MP's request). What differs in the friend's call is unknown (another tenant or guest, the friend's platform, the network); the receiver code is unchanged. Next: know the friend's client and OS, or retry with that friend.

## 27. Camera effects: mirror, brightness, soft focus, background blur and image (2026-11-24)
Code: `teams_media::effects` (portable: the NV12 image ops, the live settings `effects::set`/`current`), `teams_media::segment` (the person segmenter's runtime), `webcam` (applies them between capture and encode), `app/src/self_view.rs` (Settings → effects, background pictures), the Camera menu (`call/bar.rs`) and the pre-join rows (`prejoin.rs`); `Settings::camera_effects`. Tools: `tools/segmodel/` (model conversion, the bundled backgrounds).

**What it does (as in Teams' Camera menu and video effects):** *Mirror my video* (on by default; only our self view, never what others see, as before), *Adjust brightness* (on/off), *Soft focus* (on/off + a strength slider in the call menu), *Background*: None, Blur, three bundled pictures (Dusk, Studio, Forest: our own drawings, `tools/segmodel/backgrounds.py`), or *Choose a picture…* (open panel, any PNG/JPEG/…, decoded off the UI thread, downscaled to ≤ 1920×1080, covered and centred). Saved in Settings, applied live to a running camera (call or pre-join) through one process-wide `effects::set`. `PARLEY_DEBUG_CAMERA_FX=brightness,soft:60,blur|image:dusk|image:<path>,nomirror` overrides them for a run without saving.

**Pipeline (cross-platform):** the capture hands each NV12 frame (full or video range) to `effects::Processor` on the capture's own queue (not the UI thread), which writes a processed copy into a pooled buffer of the same format; the self view (mirrored or not) and the encoder both use that copy, so others see the effects. With every effect off nothing is copied or computed (`Effects::any`). Everything is plain Rust on byte planes; nothing is tied to AVFoundation/Vision/Core Image (on macOS only the buffer pool and locking are CoreVideo, as the capture already is). No platform acceleration was needed, so there is no acceleration trait.
- Brightness: mean luma (every 8th pixel), a gamma that brings it to 45 % (0.55–1, never darkens), eased 10 % per frame, through a 256-entry LUT on luma.
- Soft focus: the luma shrunk 4×, box-blurred, scaled back up; each pixel pulled towards it by up to 60 % × strength, weighted down where they differ by more than 8 levels and not at all from 32 (edges, eyes, hair stay).
- Background: the frame shrunk to 256×144 RGB → segmenter → person mask (smoothstep 0.25–0.75 for firmer edges, averaged with the previous mask against flicker) → upscaled to luma and chroma size → blend. Blur: each plane shrunk 8× (luma) / 4× (chroma), two box passes, scaled up. Image: converted once per (picture, size, range) to Y/Cb/Cr (BT.709).

**Segmentation choice:** MediaPipe **selfie segmenter, landscape** (256×144 input, f16, 250 KB, Apache-2.0, `crates/teams-media/assets/README.md`); 16:9 input fits the camera. Runtimes measured on this Mac (M-series, single thread, release):
| runtime | per mask | binary (stripped Parley) | notes |
|---|---|---|---|
| tract-tflite | — | — | can't load the model's custom `Convolution2DTransposeBias` |
| tract-onnx (via our tflite→ONNX converter) | 11 ms (loaded Mac) | +18.5 MB (standalone test binary) | |
| tract-nnef | 4–5 ms | **+14.2 MB** (40.1 → 54.3 MB) | 11.8 MB with fat LTO, 11.9 MB at opt-level "s": the size is tract itself |
| **ours (`segment.rs`, ~250 lines)** | **5.2 ms** | **+1.6 MB in all** (40.1 → 41.7 MB, incl. the 218 KB model, backgrounds and effects) | chosen (Boss asked to shrink the 14 MB) |
ort/onnxruntime was not tried (a native library of tens of MB). Our runtime runs the 10 op kinds the model uses (conv incl. depthwise and strided, 2×2 transposed conv, add/mul with channel broadcast, ReLU, hard-swish, sigmoid, mean, bilinear resize) on NCHW f32 with contiguous inner loops; ~33 M MACs per mask. The model goes tflite → ONNX (`tools/segmodel/tflite2onnx.py`, checked against LiteRT: max difference 3e-4 on real pictures) → our file (`export.py`); `segment::tests::matches_onnxruntime` compares our output with onnxruntime's on a test figure (max difference < 2e-3) and checks the figure is found.

**Cost per frame** (`effects::tests::cost`, release, synthetic frames, segmenter included): 720p: brightness 0.4 ms, soft focus 2.0, blur 10.2, image 7.5; 1080p: 1.1, 4.5, 18.1, 10.6.

**Measured in a call** (release build with teams-core debug assertions for the dev Keychain; app in the dev meeting with the synthetic 1280×720 camera at 30 fps, our probe `--watch` as the viewer asking for 720p; whole-process CPU from `ps` over 30 s, `footprint` at the end; single runs on a loaded Mac, ±2–4 points):
| | CPU (one core = 100 %) | footprint |
|---|---|---|
| main (65674b5), camera on, no effects | 12.6 % | 96 MB |
| this branch, effects off | 12.9 % | 97 MB |
| Adjust brightness | 15.0 % | 98 MB |
| Soft focus 60 | 24.2 % | 98 MB |
| Background blur | 37.8 % | 116 MB |
| Background image (Dusk) | 35.7 % | 120 MB |
Real camera (Logitech C920, captured at 1920×1080): effects off 19.9–20.8 % (4 runs), brightness 28.8 %; blur at 1080p would cost about 18 ms a frame (more than half a core at 30 fps). The probe decoded 1280×720 at ~27 fps with 0 lost in every run; its frames (`target/tmp/callvideo/shots/<run>/mid2-*.pgm`) show the bars blurred or replaced by the picture (the bars are no person), and the real dark room lifted from mean luma 3.8 to 21.6 with brightness on.

**Not verified / open:** segmentation quality on a real person (the runs were at night with nobody in front of the camera; the unit test uses a drawn figure); the menu and the self view by screenshot (the screen was locked: `screencapture` failed); the open panel for a picture; effects on Linux/Windows (no capture there yet, but the code is portable). Cheaper later: process at the encoded size instead of the 1080p capture, or segment every other frame.

## 28. Join speed (2026-11-24)
Code: `teams_media::audio::Opening`, `Running::camera_start`, `Backend::prepare_call`, `connected_surl` (`app/src/backend.rs`). Timing log: `RUST_LOG=join=info`.
- **The join is serial on the wire:** calling Trouter registered → epconv (needs our callback URL, from the Trouter `surl`) → conversationController join with the offer (needs epconv's controller link) → `call/acceptance` with the MP's answer → ICE + DTLS (we have only one host candidate, so there is no gathering to wait for) → rosterUpdate. Measured server time is 1.1–1.4 s, and ICE + DTLS take 0.15–0.3 s.
- **Taken off that path:**
  - The calling Trouter now connects while the pre-join screen shows. It has to be registered before epconv, and Teams keeps one registered at all times anyway.
  - The audio devices open from Join on, on their own thread (0.5–3.8 s; Voice Processing IO is the slowest). Media only takes them over when they are ready.
  - The camera opens on a blocking thread, so the roster isn't held behind it.
- **Result:** in the call 2.0 s → 1.2–1.7 s; first roster 3.8–4.1 s → 1.5–1.9 s (dev meeting, 3 runs each, `progress.md`).
- **Cold launch:** the call path isn't cold. A process's first camera and audio device listing is: 1 s, and the pre-join screen did it on the UI thread. `prejoin::warm_up_devices` does it at launch, off the UI (pre-join open 1134 → ~100 ms).

## 29. Calls on Linux (2026-11-24)

Code: `crates/teams-media`: `audio` (PipeWire host, AEC3), `decode_sw.rs`, `encode_sw.rs`, `webcam_linux.rs`, `screen_linux.rs` (each the Linux side of the macOS module with the same API, chosen by `#[path]` in `lib.rs`); `app/src/video_tile.rs` (frames drawn as images), `tray.rs` (`linux`). The macOS paths are unchanged. Tested on a ThinkPad X270 (i5, Intel HD 520, 4 threads, 7 GB), Ubuntu 24.04, GNOME on X11, PipeWire 1.0.

**Choices:**

| What | Linux | Licence | Why |
|---|---|---|---|
| Audio devices | cpal's native **PipeWire** host (`libpipewire-0.3`) | Apache-2.0/MIT | cpal's ALSA host lists ~40 raw PCMs. Its PulseAudio host played only ~30 000 of 48 000 samples/s, so the speaker queue sat at its 200 ms cap and AEC3 could not align. The PipeWire host runs mic and speaker in lockstep. Buffers are 10 ms (`BufferSize::Fixed`): the default was ~2 s of delay. Pseudo "default" nodes and speaker monitors are left out of the lists. |
| Echo cancellation | **WebRTC AEC3** in pure Rust (`sonora`), the speaker's 48 kHz frames as reference | BSD-3 | No system library, no PipeWire `echo-cancel` module to load. ~38 dB ERLE through the speaker monitor (`probe audio-bench --aec`). Noise suppression stays RNNoise, as on macOS. |
| H.264 decode | **OpenH264**, built from source by the `openh264` crate | BSD-2 | Portable, no system codec. 720p decode + BGRA: 3.3 ms/frame release (test). VA-API (HD 520 decodes H.264) is the next step. |
| H.264 encode | OpenH264: Constrained Baseline, no periodic keyframes, live bitrate/fps, Complexity Low, frame skipping off; camera BT.601, screen BT.709 (VUI) | BSD-2 | The same codec both ways. With frame skipping on, its rate control dropped ~95% of share frames at the MP's rates. x264 is GPL, and VA-API encode needs per-GPU testing. |
| Camera | V4L2 (`v4l` crate), the best mode up to 1080p30 by `camera::pick_format`, **MJPEG** (`zune-jpeg`) when raw YUYV can't do 30 fps | MIT / MIT-Apache-Zlib | Laptop webcams deliver raw YUYV only up to 360p30 (the X270: 720p at 10 fps); MJPEG gives 720p30. Decode and effects run on the capture thread, OpenH264 on its own thread (one 720p encode is ~25 ms of a core). The self view is a 640-wide mirrored BGRA copy. |
| Screen capture | X11: RandR monitors and `_NET_CLIENT_LIST` windows; **MIT-SHM** reads of the root (a screen) or the window's own **Composite** pixmap (a window: a window covering it never leaks into the share); BGRX → NV12 BT.709 | (x11rb, MIT/Apache) | The macOS share policy is unchanged: changed frames only, 1 s repeats, refresh keyframes, motion cap. Wayland needs the xdg-desktop-portal ScreenCast and PipeWire: not done. |
| Drawing frames | gpui `RenderImage` per frame, painted with the tile's `ObjectFit` and dropped from the atlas once replaced | — | gpui has no zero-copy surface on Linux. Its `img` element takes the picture's aspect ratio, which made a share overflow the stage. |

The patent licence on Cisco's OpenH264 binaries does not cover a build from source: a distributed package would use Cisco's binary (the crate's `libloading` feature) or VA-API. The stripped release binary is 76 MB (97 MB unstripped); the tarball (`scripts/bundle-linux.sh`) is 29 MB.

**CPU and memory** (release, CPU in % of one core from `/proc/<pid>/stat` over 10–20 s, private memory is RssAnon; single runs, X270 on mains power):

| State | CPU | Private RAM |
|---|---|---|
| Signed in, chat list, idle | 1.0 % | 59 MB |
| In the dev meeting, viewing a 1280×720 camera at 30 fps (maximised) | 38 % | 107 MB |
| Viewing a 1640×1080 share of moving noise (the worst case) + a 180p camera | 32 % | 139 MB |
| Sending the real camera, MJPEG 720p30 in, 1280×720 30 fps out (two threads) | 138 % | 100 MB |
| Sharing a window (806×562, htop) | 14 % | 87 MB |
| `probe share-bench display`: the 1080p screen, mostly still | 13 % | — |
| `probe share-bench synthetic`: 1640×1080 noise band, 17.5 fps | 98 % | — |

**Verified live** (dev meeting only, each run under 2 minutes, left; the Mac probe as the other side):
- **Audio:** the laptop's test tone reached the Mac at -23 dBFS, 0 underruns.
- **Video in:** 1280×720 and 960×540 cameras with every frame decoded, 0 lost, 0 PLI. A 1640×1080 share fitted on the stage beside the camera strip.
- **Camera out:** the Mac decoded the laptop's real camera at 1280×720, 30 fps, 0 lost, after the encoder thread split (~20–25 fps before). The MP asked for 360p, 540p and 720p, and each was encoded at that size.
- **Share out:** the X270 display at 1920×1080 (probe) and the htop window at 806×562 (from the app's picker: the red banner and Stop sharing work), both decoded on the Mac with 0 lost.

**Not verified / not done:**
- The **mic**: the laptop's internal mic records digital silence for every app (hardware or the mic-mute key, asked). The mic path, meter and AEC were checked through the speaker monitor instead.
- **Wayland** screen sharing (portal + PipeWire).
- The outline around a shared window. (VA-API: §30.)
- Packet loss: a heavy share (noise, ~2.4 Mbit/s keyframes over Wi-Fi) lost a few packets once; Linux caps the socket receive buffer at 208 KB unless the system's `rmem_max` is raised.
- A camera's id is its `/dev/videoN` node, which can change between plug-ins.

## 30. Hardware video on Linux: VA-API encode, TurboJPEG (2026-11-25)

Code: `crates/teams-media/src/hw.rs` (VA-API encoder, run-time libva, the child-process test), `encode_sw.rs` (`Encoder` picks VA-API or OpenH264), `webcam_linux.rs` (`turbo`: MJPEG decode). macOS is untouched (`hw` is `cfg(target_os = "linux")`).

**Where the 138 % went** (sending the X270's camera, 720p30, effects off, per frame, `RUST_LOG=teams_media::webcam=debug` prints it every 150 frames): OpenH264 encode 24.4 ms (~73 % of a core), MJPEG decode (zune-jpeg, to YCbCr 4:4:4) 8.7 ms (~26 %), 4:4:4 → NV12 1.8 ms, self view BGRA 1.7 ms, NV12 → I420 1.5 ms, copy for the encoder 0.3 ms.

**Choices:**

| What | Choice | Licence | Why |
|---|---|---|---|
| H.264 encode | **VA-API** through ChromeOS's stateless encoder, `cros-codecs` 0.0.6 over `cros-libva` | BSD-3 | Pure Rust over libva, maintained by ChromeOS, small (no GStreamer or ffmpeg runtime, both much bigger and LGPL with optional GPL parts). It builds the bitstream itself (SPS/PPS/slice headers), so the constraints are ours to set. |
| Its stream | Constrained Baseline (`VAProfileH264ConstrainedBaseline`, CAVLC, no B frames), CBR, level 3.1 up to 720p and 4 above, keyframes only on request, bitrate and frame rate live (`tune`) | | What the OpenH264 path sends. Three fixes on cros-codecs's output: the SPS is rewritten with constraint_set0/1 (it set neither) and the VUI colour description (BT.601 camera, BT.709 screen, studio range), and without VUI timing: `tune` re-sends the SPS, and a changed one on a P frame is a new sequence to decoders (OpenH264 errored until the next IDR). A forced keyframe in cros-codecs is a plain I frame; a receiver that lost its references needs an IDR, so on PLI/FIR the encoder restarts (same display, the first frame is an IDR with SPS/PPS). |
| Entrypoint | `EncSlice`, else `EncSliceLP`, from the device's entrypoints for Constrained Baseline | | By capability, not driver name: iHD and i965 (Intel), radeonsi (AMD) offer one of them; recent Intel GPUs only the low-power one. |
| libva at run time | Parley defines the 24 libva functions cros-libva calls as hidden jumps through pointers that `dlopen("libva-drm.so.2")` fills | | cros-libva links libva at build time; with these, `--as-needed` drops it, so `ldd parley` lists no libva and Parley starts on a machine without it. Hidden, so a libva that something else in the process loads (GStreamer in WebKitGTK) never lands in them. A new libva call in cros-libva shows up as libva back in `ldd`. |
| A driver that aborts | The first VA-API encoder of a process is tried in a child process (this executable with `PARLEY_VA_PROBE=1`, `teams_media::va_probe_child` at the top of `main`): a keyframe, a rate change, an IDR; 10 s timeout | | i965's full H.264 encoder (`EncSlice`) on the X270's Kaby Lake asserts in `intel_enc_hw_context_init` and aborts the process. In the child that is a failed test (SIGABRT, no core dump), and Parley uses OpenH264. Costs one 0.1 s child at the first camera or share. |
| Fallback | OpenH264 when: `PARLEY_VIDEO_SW=1`, no libva, no device, no Constrained Baseline encoder, the child test failed, or an error at start or mid-stream (the stream continues in OpenH264 from a keyframe). Logged once (`video: VA-API encoding unavailable, using OpenH264: …`), later encoders go straight to OpenH264 | | |
| MJPEG decode | **libjpeg-turbo**'s TurboJPEG, its 2.x API (3.x keeps it), linked **statically** from the system's `libturbojpeg.a` (`libturbojpeg0-dev`), straight to Y/Cb/Cr planes (no colour conversion, no upsampling; Y lands in the NV12 frame) | BSD-3 / IJG | 8.7 + 1.8 ms → ~6.3 ms per 720p frame. The camera's frames are ~220 KB, so the scalar Huffman decode dominates (the fast IDCT changed nothing). The `turbojpeg` crate wants the 3.x API (Ubuntu 24.04 ships 2.1.5) or builds it with nasm; four `extern` functions did instead. 4:2:0 and 4:2:2 here; anything else, or a frame it refuses, goes to zune-jpeg as before. YUYV cameras are unchanged. |
| NV12 to the GPU | The scaler writes NV12 (interleaved CbCr) for VA-API, I420 for OpenH264 | | The I420 round trip and the re-interleave on upload are gone. |
| H.264 decode | Stays **OpenH264** | | Viewing a 720p camera costs ~38 %, of which decode + BGRA is ~3.3 ms/frame (~10 %). gpui has no zero-copy surface on Linux, so a VA-API decode would still read the frame back and convert it to BGRA: a few % at best for a second code path. |
| VA-API JPEG decode | Not done | | The other big saving left on the camera path (~19 % of a core); the TurboJPEG path was preferred (simpler, no GPU readback). |

**New runtime libraries vs main:** none (`ldd` identical). libva and libva-drm are opened at run time when present (libva2 is usually there on desktops, since Mesa's and Intel's VA drivers depend on it; without it, OpenH264). TurboJPEG is static. Build needs `libva-dev` and `libturbojpeg0-dev` (README).

**CPU and memory** (release, % of one core from `/proc/<pid>/stat` over 15 s, private memory RssAnon; X270, i5-7300U with HD 620 (iHD 24.1), mains power, nothing else running; dev meeting, the Mac probe watching):

| State | main (OpenH264, zune-jpeg) | Now, VA-API | Now, `PARLEY_VIDEO_SW=1` |
|---|---|---|---|
| Sending the camera, 720p30 out, effects off | 138–143 % / 100 MB | **63.5 %** / 107 MB | 135.9 % / 96 MB |
| Sending the camera with background blur | — | 132 % / 125 MB | 183 % / 114 MB |
| `probe share-bench display`: the 1080p screen with the call's moving self view on it, 15 fps cap, 2.5 Mbit/s | — | 60 % / 45 MB (10 fps, 1.8 Mbit/s) | 91.5 % / 68 MB (12 fps, 0.7 Mbit/s) |
| Viewing a 1280×720 camera at 30 fps | 38 % / 107 MB | 33.8 % / 116 MB (decode unchanged: run-to-run spread) | — |

The 63.5 % by thread: the capture thread 24 % (MJPEG ~19, self view ~6), the encoder thread 11 % (scale to NV12 1.2 ms, surface upload and submit), the media thread 11 %, the UI 11–12 %. The target was well under 50 %: what is left is mostly the MJPEG decode (VA-API JPEG decode would take most of it), the call's own media and drawing, and the self view. With blur, the segmentation dominates either way. Runs during another build on the laptop read 85 % for the same camera; these were taken with the laptop otherwise idle.

**Verified live** (dev meeting, each run under 2 minutes, left at the end):
- Camera via VA-API: the Mac decoded 1280×720 at 30 fps, 0 lost, the picture right (luma dumps). The MP's 360p → 540p → 720p requests each got an encoder of that size.
- PLI: in each run the Mac probe's first frames arrived before an IDR (3–14 skipped), it sent PLIs, and decoding started at the IDR that answered them and never stopped (0 lost). Unit test: keyframe on request = IDR (NAL 5) that OpenH264 decodes after P frames and live rate changes.
- No libva (a broken `libva-drm.so.2` first on `LD_LIBRARY_PATH`): Parley started, logged the fallback once and sent 1280×720 through OpenH264, 0 lost.
- 1080p screen share via VA-API (probe on the laptop): the Mac decoded 1920×1080, 0 lost.
- i965 (`LIBVA_DRIVER_NAME=i965`): the child test aborted, the share used OpenH264.

**Not done:** VA-API decode and JPEG decode (above), AMD and NVIDIA hardware (no machine: radeonsi offers `EncSlice` for Constrained Baseline; NVIDIA's VA driver only decodes, so OpenH264), a surface pool (each frame creates its VA surface).

## How to refetch the bundles (tooling, gitignored)
1. Read the current `runtime-<hash>.js` URL from `https://teams.cloud.microsoft/v2/` (unauthenticated GET).
2. In it, `a.u = id => (a.un[id]||id) + "-" + a.uh[id] + ".js"`: `un` maps chunk ids to names (for example `432148:"calling-pluginless"`) and `uh` maps ids to hashes.
3. Fetch from `https://teams.public.onecdn.static.microsoft/teams-modular-packages/hashed-assets/<name>-<hash>.js`.
4. Beautify with `npx js-beautify`.

Working files are in `target/tmp/callrecon/`: `js/`, `pretty/`, `notes-*.md`, `chunkmap.json`.
