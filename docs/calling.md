# Calling and meetings: protocol notes (M8 recon)

Status (2026-11-03): **static analysis only.** Nothing here has been seen on the wire yet.
Sources:
- live `regionGtms` from authz (`probe gtms calling`), a read-only GET of `48:calllogs`
- the four HARs, which contain **no calling traffic at all**: no `conv`/`cc`/flightproxy/TRAP requests and no calling Trouter registration. Only the `calls-main-app` / `calling-app` UI bundles were loaded.
- the Teams v2 web calling stack, statically reverse engineered: chunk `calling-pluginless-<hash>.js` (about 3.2 MB) plus `cmd-trouter`, `services-calling-service-adapters` and `calling-pluginless-waimea-session`. They were fetched by chunk id from `runtime-<hash>.js` (see "How to refetch" at the end).

Line refs like `P:45306` point into `target/tmp/callrecon/pretty/pluginless.js` (js-beautify output, gitignored). They are only valid for build `runtime-7241ac84dada760f`.

Everything marked **[capture]** must be confirmed with the capture checklist at the end before M9 code depends on it.

## 1. Big picture

- The web client uses **NGC signaling** (the Skype "next-gen calling" conversation service) over HTTPS, with **Trouter callbacks**, plus **standard browser WebRTC** for media:
  - unified plan, max-bundle, rtcp-mux, DTLS-SRTP, standard TURN
  - the SDP is rewritten into a Microsoft dialect before it goes on the wire.
- There is only **one configured HTTP entry point**: `calling_conversationServiceUrl` ("epconv"). Every later URL (`conversationController`, `links.*`, `callNotification.links.attach`, call-leg links) is a **link returned by the server**. The client never builds `*.cc.skype.com` URLs itself.
- **The server talks back by POSTing to callback URLs that the client puts in each request.** These are Trouter URLs: `<trouter surl>callAgent/<sessionId>/<8-hex causeId><suffix>`.
- Media: the client offers SDP in the join POST; the answer arrives over Trouter. Screenshare is an extra `m=video` (`label:applicationsharing-video`) on the same PeerConnection.

## 2. Endpoints (regionGtms, EMEA tenant)

| Key | Value | Used by the web stack? |
|---|---|---|
| `calling_conversationServiceUrl` | `https://api-emea.flightproxy.teams.microsoft.com/api/v2/epconv` | **yes**: start / join POST |
| `calling_conversationServiceBaseUrl` | `https://api.flightproxy.teams.microsoft.com/api/v2/ep/api.conv.skype.com` | not seen |
| `calling_callControllerServiceUrl` | `https://emea.cc.skype.com` | no (cc URLs come back as links) |
| `calling_potentialCallRequestUrl` | `…flightproxy…/api/v2/ep/emea.cc.skype.com/cc/v1/potentialcall` | not in the pluginless stack |
| `calling_registrarUrl` | `https://teams.microsoft.com/registrar/prod/V2/registrations` | yes: Trouter registration (we already use it for chat) |
| `calling_trouterUrl` | `https://go-eu.trouter.teams.microsoft.com/v3/c` | yes: the Trouter socket (we use `/v4/c`) |
| `calling_keyDistributionUrl` | `https://api-emea.flightproxy.teams.microsoft.com/kd` | no: native SlimCore only (E2EE keys) |
| `calling_udpTransportUrl` | `udp://api-emea.flightproxy.teams.microsoft.com:3478` | no: native SlimCore only |
| `calling_callStoreUrl`, `calling_sharedLineOptionsUrl`, `calling_uploadLogRequestUrl` | `…flightproxy…/api/v2/ep/…` | log upload only |
| `callingS2S_*` (Broker, CallController, ConversationService, MediaController, PlatformMediaAgent, …) | `api.*.skype.com` | no: service-to-service |

- The TURN credential endpoint (TRAP, `relayConfig.Service.tokenUrl`) is **not** in `regionGtms`. The host app pushes it in through `relayConfig`, from a chunk we did not fetch. **[capture]**
- Call history: chat service `GET /v1/users/ME/conversations/48:calllogs/messages?view=msnp24Equivalent&pageSize=N` (verified live, see §8).

## 3. Headers and auth (P:38072–38135)

```
X-Microsoft-Skype-Chain-ID:   <callId uuid>        (correlation id; the server may replace it)
X-Microsoft-Skype-Message-ID: <8-hex causeId><rest of a fresh uuid>
X-Microsoft-Skype-Client:     <clientName>/<platformId>/<uiBuildVersion>/os=..;osVer=..;deviceType=..;browser=..;browserVer=..;experienceName=../TsCallingVersion=<v>/Ovb=<v>   [capture exact value]
X-MS-Migration: True
Authorization: Bearer <AAD token, audience https://ic3.teams.office.com>   or   X-Skypetoken: <skypetoken>
MS-Teams-Ring / MS-Teams-Region / MS-Teams-Partition   (optional)
Content-Type: application/json
```

- **Token negotiation:** the first request advertises what the client supports. On a 401, the client reads `WWW-Authenticate: … token_types="skype aad cae"` and retries with an allowed type.
- **Which token epconv accepts is unknown. [capture]** If the Skype token is accepted, it is the simplest option for us. The AAD audience `https://ic3.teams.office.com` is our fallback (FOCI can mint it).

## 4. Trouter for calling

- The socket and registrar are the ones we already run for chat (`crates/teams-core/src/trouter.rs`, `docs/protocol.md` "Real-time"). The registrar body has the same shape: `clientDescription{appId, templateKey, platform, languageId, aesKey:"", platformUIVersion, productContext?}`, `registrationId`, `transports.TROUTER[{context, path:surl, ttl}]`. Unregister with `DELETE <registrar>/<registrationId>`.
- **The calling registration values (`appId`, `templateKey`, `context`) are not in the fetched chunks. [capture]** Without the right registration, incoming-call pushes (eventId 107) will not reach us. Outgoing calls and meeting joins only need the `callAgent/…` callback URLs to land on our socket. Our chat registration may already be enough for that, because the URLs are path-routed under our `surl`. **[capture]**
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
- How the scheduled-meeting `conversationUrl` is obtained (from a thread event, or via create → 409) is **[capture]**.

### 5b. Incoming 1:1 call (client is the answerer)
```
Trouter push {evt:107, gp: base64(JSON) | cp: base64(deflate(JSON))}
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

Which path a meeting uses is **[capture]**.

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
- `endpointId` is one UUID per app instance. `participantId` and `callId` are per call and probably client-generated UUIDs **[capture]**.
- The values of `applicationType`, `endpointCapabilities` (base `64|1024`, ECS-dependent) and `endpointMetadata` are **[capture]**.

### 6b. Join (P:41234)
The same as create, but **without** `participants.to`, `broadcast` and `contentSharing`. `conversationRequest.links` holds only `conversationEnd, conversationUpdate, localParticipantUpdate, addParticipantSuccess, addParticipantFailure, receiveMessage`. Optional `participants.from.applyServerMute`.

### 6c. Conversation response / `conversationUpdate` push
`{conversationController, sequenceNumber, state, meetingInfo, selfParticipant, roster, links{leave, mute, unmute, admit, admitAll, removeParticipant, addModality, updateEndpointState, updateEndpointMetadata, publishState, removeState, updateMeetingSettings, notificationLinks, getAllParticipants, …}}`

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
| Self mute | local track mute, then POST `links.updateEndpointState` | `{from, endpointState{…, state{isMuted:true}, endpointStateSequenceNumber:++n}}` |
| Unmute when server-muted | POST `links.unmute` | `{from, mediaTypes:["audio"]}` |
| Mute others | POST `links.mute` | `{from, scope:"all"\|"specified", muteParticipants:[{id}], mediaTypes:["audio"]}` |
| Admit | POST `links.admit` | `{participants{from, to:[{id,displayName}]}, links{admitSuccess,admitFailure}}` |
| Admit all | POST `links.admitAll` | `{participants{from}, links{admitAllStatus}, operationId}` |
| Hold / resume | POST `links.hold`, then the `resume` link | `{hold{holdType, links{holdCompletion}}}` / `{resume{links{resumeCompletion}}}` |
| Raise hand | POST `links.publishState` | `{from, publishedState{stateType:"raiseHands", level, content, sequenceNumber}}` (`level`/`content` **[capture]**) |
| Keepalive | POST `links.callLeg` | `{callParticipantUpdate:{}}` |

End codes: 0 success, 302 redirected, 408 timeout, 409 conflict (rejoin at `Location`), 487 cancel, 603 reject.

## 7. Media (browser path)

### SDP transport
- Plain-text SDP in `mediaContent.blob`, with `contentType "application/sdp-ngc-1.0"` (`sdp-ngc-0.5` is also accepted). No base64, no compression.
- **No trickle ICE.** The offer is sent once gathering is "done":
  - meetings: the first host candidate (`iceHostCandidateOnly`)
  - 1:1 calls: the first relay candidate
  - otherwise a 20 s timeout.

### MS-SDP dialect (`toMsSdp` P:70498, reversed by `fromMsSdp`)
- Every m-line is labelled `a=label:main-audio | main-video | applicationsharing-video | data`.
- The proto says **`RTP/SAVP` even with DTLS**. The fingerprint is moved into each m-line.
- `a=x-ssrc-range:<first>-<last>` is added: 1 SSRC, or 100 with simulcast. `a=rid` and `a=simulcast` are stripped before sending and rebuilt for the browser on receive.
- In extmap URIs, `/` is replaced by `\` (abs-send-time, transport-cc).
- `x-signaling-fb` attributes:
  - audio: `a=x-signaling-fb:* x-message app recv:dsh`
  - video: `a=x-signaling-fb:* x-message app send:src recv:src,vc`
- Session bandwidth `b=CT:7000`. RTCP feedback is collapsed to `a=rtcp-fb:* <fb>`.
- The data channel goes out as `m=x-data 9 RTP/SAVP 127 126`, `a=rtpmap:127 x-data/90000`, `a=x-data-protocol:sctp`, `a=label:data`, and comes back as `m=application … webrtc-datachannel`, `a=sctp-port:5000`.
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
- TRAP is `GET <tokenUrl>` with `api-version: 2`, Bearer (AAD) or `X-Skypetoken`. The response is `{expires, tokens:[{realm:"rtcmedia", username, password}]}`, refreshed early. The URL, ports and TTL are **[capture]**.
- **Server ICE-lite:** unknown for the default path **[capture]**. The alternative Waimea path (off by default) builds a remote SDP with `a=ice-lite`, TCP-passive server candidates and a non-standard `a=sctp-init`.

### Security
- **DTLS-SRTP.** SDES (`a=crypto`) is only a legacy MSRTC/SIP fallback.
- The `/kd` key distribution and E2EE exist only in the native/Electron stack. The web client doesn't do E2EE calls.

### Codecs
- **Audio:** Opus/48000/2 with forced `usedtx=1`; also CN/48000, G722, PCMU/PCMA, telephone-event. RED is renumbered to PT 97 and written as `RED/8000` on the MS side.
  - The encoded-streams worker (off by default) handles custom codecs `x-much2`/`x-much3`/`SATINFB`. It is not used for encryption.
- **Video:** H.264 only (AV1 off by default; client offers drop VP8/VP9).
  - Send profile `42C02A` (Constrained Baseline 4.2), receive profile `64001f` (High 3.1), packetization-mode 1.
  - The server states its receive limits in the fmtp: `max-fs`, `max-mbps`, `max-fps` (×100), `max-br`.
  - Resolution ladder from 320x180@7 to 1920x1080@30.
- **RTCP feedback:** goog-remb, transport-cc, ccm fir, nack, nack pli.
- **Header extensions** (whitelist): abs-send-time, transport-wide-cc-01, video-layers-allocation00, sdes:mid, sdes:rtp-stream-id, repaired-rtp-stream-id, AV1 dependency descriptor.
- **Screenshare (VBSS):** H.264 on its own `m=video`, captured at up to 1920x1080 @ 15 fps (falls back to 7.5 / 3.75 / 1.87), `contentHint "text"`. Bandwidth ladder from 80 kbps to 3 Mbps.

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
4. **An MS-SDP ↔ standard SDP translator** (str0m wants `a=mid` everywhere).
5. An audio jitter buffer with packet-loss concealment.

M10 spike order:
1. DTLS against a real MP (certificate type, DTLS version, role).
2. ICE via TRAP TURN over UDP, then forced TCP/TLS 443.
3. Feed a captured MS-SDP answer and a re-offer into str0m.
4. Bring up the data channel and MCP `syn`.
5. Opus both ways; H.264 send and receive, including screenshare.
6. Measure CPU and latency on macOS.

Sources: crates.io pages for `str0m`, `dimpl`, `is`, `rtc`, `webrtc`, `turn-client-proto`; github.com/algesten/str0m, github.com/webrtc-rs/rtc, webrtc.rs/blog/2026/01/31/async-friendly-webrtc-architecture.html, github.com/firezone/firezone (rust/), github.com/ystreet/turn-proto.

## 10. Open questions
1. Which calling Trouter registration (`appId`/`templateKey`/`context`) the web client uses, and whether our chat registration already receives `callAgent/…` callbacks.
2. Does epconv accept `X-Skypetoken`, or only an AAD/CAE token (ic3 audience)?
3. The exact `X-Microsoft-Skype-Client` value, `applicationType`, `endpointCapabilities`, `endpointMetadata`.
4. How the join URL for a scheduled meeting is obtained, and the full `meetingInfo`.
5. The TRAP `tokenUrl`, relay ports and credential TTL.
6. The real MS-SDP on the wire, both ours and the MP's: ICE-lite, candidate ports, `x-*` values, `m=x-data` details.
7. Screenshare via renegotiation or reinviteless in a meeting.
8. The MCP JSON schemas (dsh, ControlVideoStreaming, video-source subscriptions).
9. Live ECS overrides of the bundle defaults: AV1, multi-stream, RED, reinviteless maxima.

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

## How to refetch the bundles (tooling, gitignored)
1. Read the current `runtime-<hash>.js` URL from `https://teams.cloud.microsoft/v2/` (unauthenticated GET).
2. In it, `a.u = id => (a.un[id]||id) + "-" + a.uh[id] + ".js"`: `un` maps chunk ids to names (for example `432148:"calling-pluginless"`) and `uh` maps ids to hashes.
3. Fetch from `https://teams.public.onecdn.static.microsoft/teams-modular-packages/hashed-assets/<name>-<hash>.js`.
4. Beautify with `npx js-beautify`.

Working files are in `target/tmp/callrecon/`: `js/`, `pretty/`, `notes-*.md`, `chunkmap.json`.
