# Teams internal protocol notes

Observed from the web client (`clientVer=1415/26100212018`) in October 2026. Identifiers are replaced with placeholders:
- `{me}`: our user object ID; MRI is `8:orgid:{me}`
- `{region}`: chat region, e.g. `de`
- `{geo}`: e.g. `emea`
- `{conv}`: conversation ID

Sources: our own HAR captures, plus purple-teams, mautrix-teams and ic3 (see `plan.md`).

## Hosts
The web client calls everything through proxies on `teams.cloud.microsoft`. The `location` headers expose the backend hosts. Both forms work with a skypetoken; the native client should use the hosts that `authz` returns in `regionGtms`.

| Service | Web proxy path | Backend |
|---|---|---|
| chat (chatsvc) | `/api/chatsvc/{region}/v1/...` | `https://{region}.ng.msg.teams.microsoft.com/v1/...` |
| teams/channels (CSA) | `/api/csa/{geo}/api/v1|v3/...` | `chatsvcagg` |
| middle tier | `/api/mt/{geo}/beta/...`, `/api/mt/{geo}/v2.0/...` | |
| presence (UPS) | `/ups/{geo}/v1/...` | `presence.teams.microsoft.com` |
| registrar | `/registrar/prod/V2/registrations` | |
| skypetoken | `https://teams.microsoft.com/api/authsvc/v1.0/authz` | |
| AMS (images) | none; called directly | `https://{region}-prod.asyncgw.teams.microsoft.com` |
| Trouter | none; called directly | `wss://go-{geo-short}.trouter.teams.microsoft.com/v4/c` |

## Auth (verified in M1)
- Webview: `GET https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize`
  - Query: `client_id=1fec8e78-bce4-4aaf-ab1b-5451cc387264`, `response_type=code`, `response_mode=query`, `redirect_uri=https://login.microsoftonline.com/common/oauth2/nativeclient`, `scope=https://api.spaces.skype.com/.default openid profile offline_access`, PKCE S256, `prompt=select_account`.
  - The flow ends with a navigation to `nativeclient?code=…`.
- Code exchange: `POST /organizations/oauth2/v2.0/token` with `grant_type=authorization_code` and `code_verifier`.
- Refresh: `POST /{tenant}/oauth2/v2.0/token` with `grant_type=refresh_token` and `scope=<audience>/.default openid profile offline_access`.
- Skypetoken: `POST https://teams.microsoft.com/api/authsvc/v1.0/authz` with `Authorization: Bearer <spaces token>`, `ms-teams-authz-type: ExplicitLogin` and an empty body.
  - The response has `tokens.skypeToken`, `tokens.expiresIn` (about 2 h), `region` and `regionGtms`.

## Common chatsvc headers
```
behavioroverride: redirectAs404
x-ms-test-user: False
x-ms-migration: True
clientinfo: os=mac; osVer=10.15.7; proc=x86; lcid=en-gb; deviceType=1; country=gb; clientName=skypeteams; clientVer=1415/26100212018; utcOffset=+01:00; timezone=...
content-type: application/json
x-ms-request-priority: 0          (10 for typing)
Authentication: skypetoken=<token>   (verified in M1 against {region}.ng.msg.teams.microsoft.com)
```

## Messages
**Send:** `POST .../users/ME/conversations/{conv}/messages`
```json
{"id":"-1","type":"Message","conversationid":"{conv}","conversationLink":"blah/{conv}",
 "from":"8:orgid:{me}","fromUserId":"8:orgid:{me}",
 "composetime":"<iso>","originalarrivaltime":"<iso>",
 "content":"<p>test</p>","messagetype":"RichText/Html","contenttype":"Text",
 "imdisplayname":"<display name>","clientmessageid":"<random u64 as string>",
 "callId":"","state":0,"version":"0","amsreferences":[],
 "properties":{"importance":"","subject":"","title":"","cards":"[]","links":"[]","mentions":"[]",
               "onbehalfof":null,"files":"[]","policyViolation":null,"formatVariant":"TEAMS"},
 "crossPostChannels":[]}
```
The response is `201 {"OriginalArrivalTime":<ms>}`. **That timestamp is the message ID.**

**Edit:** `PUT .../conversations/{conv}/messages/{msgId}`
- Send the same body with `"id":"{msgId}"`, the new `content`, `"version":"<iso now>"` and `properties.edittime: <ms now>`.
- `clientmessageid` stays the same as the original.
- The body replaces the whole message: anything left out is gone for everyone. Keep the mention spans plus `properties.mentions`, the inline `<img>` tags plus `amsreferences`, and the Reply `<blockquote>` plus `properties.qtdMsgs` (`chat::edited`). Verified 2026-11-02 in `48:notes`: an edited image message kept its image and `amsreferences`. The server prefixes an inline image's `id` attribute with `x_` on each save (`itemid` and `src` are unchanged).

**Delete:** `DELETE .../conversations/{conv}/messages/{msgId}?behavior=softDelete`. Returns `200 null`.

**Typing:** `POST .../messages` with `{"content":"","contenttype":"Application/Message","messagetype":"Control/Typing"}`.

**Reaction:** not captured yet. From research: `PUT .../messages/{msgId}/properties?name=emotions` with body `{"emotions":{"key":"like","value":<ms>}}`; `DELETE` removes it.

## Inline images (AMS)
1. `POST https://{region}-prod.asyncgw.teams.microsoft.com/v1/objects/`
   - Headers: `x-ams-post-sharing-mode: Inline`, `x-ms-client-version`, `ms-cv: <uuid>`.
   - Body: `{"type":"pish/image","permissions":{"{conv}":["read"]},"sharingMode":"Inline","filename":"MicrosoftTeams-image.png"}`.
   - Response: `201 {"id":"0-nde-d2-<hex>"}`.
2. `PUT .../v1/objects/{id}/content/imgpsh` with `content-type: application/octet-stream` and the raw bytes. Returns `201`.
3. Send a message whose content is `<p><img src=".../v1/objects/{id}/views/imgo" itemtype="http://schema.skype.com/AMSImage" itemscope="png" width=.. height=.. id="{id}" itemid="{id}" ...></p>`, with `amsreferences: ["{id}"]` and `properties.blurHash`.
4. Viewing: `GET .../v1/objects/{id}/views/imgo` with `Authorization: skype_token <token>`; verified in M3. The web client uses a cookie set by `POST .../v1/skypetokenauth` instead. `Authentication: skypetoken=` returns 401 here.

## Image file attachments (verified 2026-11-02)
- Pasted or attached images are uploaded to the sender's OneDrive and listed in `properties.files` (a JSON string), like any file: `fileName`, `fileType` (`png`…), `objectUrl` (SharePoint), `fileInfo.shareUrl`, `sharepointIds`.
- Images also carry `filePreview: {previewUrl, previewWidth, previewHeight}`. `previewUrl` is an AMS URL, `https://{region}-prod.asyncgw.teams.microsoft.com/v1/objects/{id}/views/imgo`, and the width/height are the original image's.
- The web client draws the thumbnails from that AMS object, not from SharePoint (`teams3.har`: `GET …/views/imgo?v=1` then `…/views/img_thumb_small?v=1`, cookie auth). Fetching with `Authorization: skype_token <token>` works (live).
- `GET …/v1/objects/{id}/` (no view) lists the object's views with their sizes. For a 5084×2592 screenshot: `imgo` is a downscaled JPEG (~42 KB), `img_small` ~26 KB, `imgpsh_fullsize` is the original PNG (~950 KB).
- The app shows image attachments with an AMS preview as thumbnails (`imgo`) and opens `imgpsh_fullsize` full size on click (`richtext::attachments`). Other files stay links.
- Copy image and Download fetch `imgpsh_fullsize` (the original file, same skype-token GET) and save it under the file's `fileName`; checked live (read-only): the saved file is the original 5084×2592 PNG.
- "Open in browser" and "Copy link" use `fileInfo.shareUrl` (a OneDrive sharing link, `https://{tenant}-my.sharepoint.com/:i:/g/personal/…`), falling back to `objectUrl`.
- **Not captured yet:** sharing a file ("Share"), and "Favorite" on a file. `teams2`–`teams5.har` only have chat-list favorites (`conversationFolders` `AddItem`/`RemoveItem` on the `~Favorites` folder), no OneDrive/SharePoint favorite or follow call. Both menu items are disabled. Forwarding a message is under "Save, forward and pin messages".

## Sending file attachments (verified 2026-11-23 in `48:notes`)
No capture has the official client's upload (`teams2`–`teams5.har`); the message shape comes from a file a colleague sent from Teams (Boss's cache), and our sends were compared against it key by key (all 25 keys of the entry match).
- **Chats:** upload to the sender's OneDrive with Graph (FOCI Graph token):
  - Up to 4 MB: `PUT https://graph.microsoft.com/v1.0/me/drive/root:/Microsoft%20Teams%20Chat%20Files/{name}:/content?@microsoft.graph.conflictBehavior=rename`, raw bytes. Returns the `driveItem` (201). A name that's already taken comes back renamed like Teams does it: `parley-attach-test 1.txt` (verified).
  - Over 4 MB: `POST …/root:/Microsoft%20Teams%20Chat%20Files/{name}:/createUploadSession` with `{"item":{"@microsoft.graph.conflictBehavior":"rename"}}`, then `PUT {uploadUrl}` (no bearer) with `Content-Range: bytes a-b/total` chunks of 3.2 MB (a multiple of 320 KiB); the last one returns the `driveItem`. **Not run live** (the test files were kept tiny).
  - `GET /v1.0/me/drive/items/{id}?$select=id,name,webUrl,parentReference,sharepointIds` for the SharePoint ids the message needs.
  - Sharing, as Teams does it (`permissionScope: "SpecificPeople"`, a `/:t:/g/personal/…` link): `POST /v1.0/drives/{driveId}/items/{id}/createLink` with `{"type":"edit","scope":"users","recipients":[{"objectId":"<member oid>"}…]}` (the chat's members except us). Returns `{"id":<shareId>,"roles":["write"],"link":{"webUrl":<shareUrl>,…}}`. Verified with no recipients (`48:notes`); with colleagues as recipients **not run live**.
- **Channels:** the same simple/session upload under the channel folder: `PUT /v1.0/drives/{driveId}/items/{filesFolder id}:/{name}:/content?@microsoft.graph.conflictBehavior=rename` (`filesFolder` above). No link: the team's site already grants its members access, and Teams' channel files carry none. **Not run live** (no posting in channels).
- **Message:** a normal send whose `properties.files` (a JSON string) lists one entry per file. `content` is `""` for files alone, like Teams. Entry (`teams::file_entry`):
```json
{"@type":"http://schema.skype.com/File","version":2,"id":"<listItemUniqueId>","itemid":"<listItemUniqueId>",
 "fileName":"a.txt","fileType":"txt","type":"txt","title":"a.txt","state":"active",
 "baseUrl":"https://{t}-my.sharepoint.com/personal/{me}/","objectUrl":"<driveItem webUrl>","openUrl":null,
 "altText":null,"chicletBreadcrumbs":null,"providerData":"","botFileProperties":{},"isUploadError":null,
 "progressComplete":null,"publication":null,"site":null,"permissionScope":"SpecificPeople",
 "fileChicletState":{"serviceName":"p2p","state":"active"},
 "fileInfo":{"itemId":"<driveItem id>","fileUrl":"<webUrl>","siteUrl":"<baseUrl>","serverRelativeUrl":"",
             "shareUrl":"<link webUrl>","shareId":"<link id>"},
 "filePreview":{"previewUrl":"","previewHeight":0,"previewWidth":0},
 "sharepointIds":{"driveId":…,"listId":…,"listItemUniqueId":…,"siteId":…,"siteUrl":"https://{t}-my.sharepoint.com/personal/{me}","webId":…}}
```
  A channel file has `fileChicletState.serviceName: "teams"`, `permissionScope`, `shareUrl` and `shareId` null, and the site URL without the trailing slash. The server adds `atp` (Safe Links) to others' copies on its own.
- An edit sends the whole body again, so `chat::edited` keeps the original `files` (before 2026-11-23 an edit dropped them).
- Cleanup used for tests: `DELETE /v1.0/drives/{driveId}/items/{id}` (204), then a GET of the content is 404.

## Short videos in messages (AMSVideo, verified 2026-11-19, read-only)
- A recorded or pasted clip arrives as `<p><video src="https://{region}-prod.asyncgw.teams.microsoft.com/v1/objects/0-wcde-d3-{hex}/views/video" itemscope="" itemtype="http://schema.skype.com/AMSVideo" width="720" height="1280" data-duration="PT9S" alt="Media"></video></p>`; `properties` has no `files`.
- `GET …/v1/objects/{id}` (skype token) lists its views: `original`, `video` (~2.1 MB MP4 for 9 s), `video_360p_…`/`video_480p_…`, `audio_…`, `thumbnail` / `thumbnail_fullsize` (~230 KB JPEG), `thumbnail_resized` (~14 KB), `transcript`. `GET …/views/thumbnail` returns the JPEG; `imgo` is 400 for a video.
- `views/video` without auth is 401, so the browser can play it only with a Teams web session (the AMS cookie from `POST …/v1/skypetokenauth`); not checked.
- The app draws a tile: the `thumbnail` view fitted to 400×300, then "▶ Video 0:09", both linking to `views/video` (`richtext::to_display_html`).

## Cards in messages (verified from the cache 2026-11-05)
No new endpoint: cards arrive in ordinary messages (history and Trouter). Two shapes in Boss's cache (668 messages):
- **`messagetype: RichText/Media_Card`** (bots, Workflows, connectors; 650 messages from Workflows, Leapsome and Atlassian ChatOps/Opsgenie). `content` is `<URIObject type="SWIFT.1" url_thumbnail="…">Card - access it on <a href="https://go.skype.com/cards.unsupported">…</a>. <Title>Card</Title><Swift b64="…"/></URIObject>`. The `b64` attribute is standard base64 of a Bot Framework activity: `{type:"message/card", attachments:[{contentType, content}], channelData, properties, …}`. All 650 were `application/vnd.microsoft.card.adaptive` (versions 1.0, 1.2 and 1.5). Workflows cards carry `msTeams.width: "full"`.
- **`properties.cards`** (a JSON string) on `RichText/Html` messages: link previews ("unfurls") from message extensions, e.g. Jira, Confluence Cloud, YouTube. Each is `{appId, appName, appIcon, cardClientId: "app-preview-card-…", contentType, content}`, with an Adaptive Card as `content`; `sourceType: "APP_INSTALL_TO_CONVERSATION"` is the "Add Jira to this chat to see a preview" card. An `application/vnd.microsoft.teams.messaging-announcementBanner` entry is the banner image of an announcement post (not a card).
- Card image URLs from apps go through Teams' URL proxy: `https://{region}-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=<encoded>`. It's an AMS host, so we fetch it with the skypetoken like other AMS images; checked live (read-only, Opsgenie and Confluence icons load). The proxy returns the original: Opsgenie's alert icon is a 10000×10000 PNG, so the app downsizes card images to 1120 px.
- The web client also knows `application/vnd.microsoft.card.hero`, `…card.thumbnail` and `application/vnd.microsoft.teams.card.o365connector` (constants in the `teams3.har` bundle). No message of those types is in the captures or the cache; the parser follows the Bot Framework and `MessageCard` schemas.
- Actions: `Action.OpenUrl` (and a connector's `OpenUri`) open a URL. `Action.Submit` (often `msteams.type: "task/fetch"`), `Action.Execute`, `Action.ShowCard`, `Action.ToggleVisibility`, `refresh` and connector `ActionCard`/`HttpPOST` go to the bot (invoke). Not captured; the app shows them disabled.

## Presence
**Set:** `PUT /ups/{geo}/v1/me/forceavailability/` with `{"availability":"DoNotDisturb"}`.

Headers:
```
x-ms-client-user-agent: Teams-V2-Web
x-ms-client-type: cdlworker
x-ms-endpoint-id: <uuid>
x-ms-session-id: <uuid>
x-ms-client-version: 1415/26100212018
x-ms-client-caller: TeamsClient:setPresenceAvailability
x-ms-correlation-id: <uuid>
```

Other endpoints seen: `PUT me/endpoints/`, `POST presence/getpresence/`, `POST pubsub/subscriptions/{endpointId}`.

## Pseudo-conversations (feeds)
`48:notifications` (activity), `48:mentions`, `48:calllogs`, `48:saved`, `48:starred`, `48:threads`, `48:annotations`, `48:notes`, `48:tagmentions`. Read them with `GET .../conversations/{id}/messages`.

Activity read state (`captures/teams5.har`, checked live):
- Each feed item has `properties.isread` (`true`/`false`, sometimes as a string).
- Opening one item: `PUT .../conversations/48:notifications/messages/{id}/properties?name=isread` with `{"isread":"true"}`.
- Opening the Activity tab: `PUT .../conversations/48:notifications/properties?name=consumptionhorizon` with `{newestId};{now};{clientMessageId}`.
- **Mark all as read** does not touch the items' `isread`. It sends `consumptionHorizonBookmark = "0;{now};0"`, then the consumption horizon. Items that arrived before that bookmark time count as read: after a web mark-all, 101 items still had `isread=false`.
- The bookmark is read back with `GET .../conversations/48:notifications?view=msnp24Equivalent` → `properties.consumptionHorizonBookmark`.

Call history, `48:calllogs` (checked live 2026-11-03, read-only; the HARs have no call-log traffic):
- `GET .../conversations/48:calllogs/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize=50`. Each message is `messagetype: Text`, `content: "Call Logs for Call {callId}"`, `s2spartnername: concore_gvc`, sent "from" us; 50 entries reached back four months.
- The call is in `properties["call-log"]`, a JSON **string**:
  - `startTime`, `connectTime` (absent when never connected), `endTime`: RFC 3339. Duration = end − connect.
  - `callDirection`: `incoming` / `outgoing`. `callState`: `accepted`, `missed`, `declined`.
  - `callType`: `twoParty` or `multiParty`. New Teams logs most person-to-person calls as `multiParty` with two `participants`, so the type alone doesn't mean a group call.
  - `originator`, `target` (MRIs, `target` null for group calls), `originatorParticipant` / `targetParticipant` / `participantList[]` as `{id, tenantId, type, displayName, applicationType, alternateId}`. `displayName` is usually set only on the originator. `type` is `default`, `voicemail` (the callee's voicemail took it) or `callParkService` (`28:` id, transferred calls).
  - `participants[]`: MRIs (`null` for `twoParty`).
  - `threadId`: the chat the call was started from: `19:…@thread.v2` (group chat), `19:{a}_{b}@unq.gbl.spaces` (1:1), presumably `19:meeting_…` for meetings (none in our history). `messageId` is `"0"` when set.
  - Also `callId`, `userParticipantId`, `sharedCorrelationId`, `sessionType` (`default`), `callAttributes`, `transferInfo`, `forwardingInfo` (`{forwardingType: "unanswered", forwardingDestinationType: "voicemail", acceptedBy}`).
- Read state: no per-item `isread`. The conversation (`GET .../conversations/48:calllogs?view=msnp24Equivalent`) has `properties.consumptionhorizon = "{id};{ms};{id}"`; it pointed at an entry a week older than the newest, presumably where official Teams' history was last viewed (not captured). Missed calls with a larger id are unseen (our rail badge). We never write it.
- `threadProperties.productThreadType = StreamOfCallLogs`, `originalThreadId = 19:teamsstream_calllogs_{oid}@thread.v2`.

## Sidebar (CSA)
- Request: `GET {regionGtms.chatSvcAggAfd}/api/v3/teams/users/me?isPrefetch=false&enableMembershipSummary=true`
- Headers: `Authorization: Bearer <chatsvcagg token>`, `x-skypetoken`.
- Response: `{teams[], chats[], users, metadata, conversationFolders, privateFeeds}`.
  - `teams[].channels[]` carries `displayName`, `isGeneral`, `channelType`, `isFavorite`, `isMuted` and `lastMessage`.
  - `chats[]` carries `title` (null for 1:1 and untitled chats), `chatType` (`chat`/`meeting`), `isOneOnOne`, `isRead`, `hidden`, `members[{mri, role}]`, `lastMessage` and `consumptionHorizon`.
  - Meeting chats (`chatType: meeting`) also carry `meetingInformation{meetingJoinUrl, endTime, location, isCancelled, iCalUid, exchangeId, …}` (verified 2026-11-04, 124 meeting chats); the app's meeting chat Join opens `meetingJoinUrl`. No field says whether the meeting is in progress.
- Many fields can be explicit `null`: `isMuted`, and every field of an empty `lastMessage`.
- `privateFeeds[]` holds the `48:` streams (`48:notes`, `48:annotations`, `48:notifications`, `48:calllogs`, `48:mentions`, `48:threads`, `48:saved`, …) in the same shape as a chat: `id`, `threadType` (`streamofnotes` for notes to self), `members` (just us), `lastMessage` and `properties`. Notes to self is listed here, never in `chats[]`, and Teams shows it under Chats as "<name> (You)". It was listed **twice** in one live response (2026-11-23, identical entries). Read-only, verified live.
- A Meet now thread (e.g. the dev meeting) is in neither list. Its `GET {chatService}/v1/users/ME/conversations/{id}` has an empty `lastMessage` when only call events (`Event/Call`) were posted, so its time is the newest message in the thread itself (verified live 2026-11-23).

## History (chatsvc)
- Request: `GET {chatService}/v1/users/ME/conversations/{urlencoded conv}/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize=N&startTime=<ms>`
- Messages come newest first and include only those at or after `startTime` (`1` = everything).
- To page older, follow `_metadata.backwardLink`.
- `backwardLink` keeps the request's `startTime` (seen live 2026-11-02 on `48:notifications`: `...messages?startTime=<same ms>&syncState=…&pageSize=5&view=…`). Following it from an incremental sync therefore stops at that time; it does not continue into older history. The app keeps such links as per-conversation "gaps" (`teams-store::sync`) and fills them before the normal scroll-back cursor.
- `_metadata.syncState` has the same value as `backwardLink`; it is **not** a "what's new" cursor.
- System events (seen live 2026-11-19 in a new group chat, `startTime=1`): the creation gives `ThreadActivity/AddMember` with `<addmember><eventtime/><initiator>{mri}</initiator><rosterVersion/>` then one `<target>{mri}</target><detailedtargetinfo><id>{mri}</id></detailedtargetinfo>` per member, the initiator included; a rename gives `ThreadActivity/TopicUpdate` with `<topicupdate><eventtime/><initiator/><value>{name}</value></topicupdate>`. No `imdisplayname`; `from` is the thread itself. Names come from the member profiles.
- Trouter also pushes `ThreadActivity/MemberConsumptionHorizonUpdate` as a `NewMessage` with **no `id`** (JSON content `{user, consumptionhorizon, …}`): a read-receipt signal, not history. The app drops it with `Control/*`.

## Profiles (middle tier)
- Request: `POST {regionGtms.middleTier}/beta/users/fetchShortProfile?isMailAddress=false&enableGuest=true&skypeTeamsInfo=true&canBeSmtpAddress=false&includeIBBarredUsers=true&includeDisabledAccounts=true`
- Body: a JSON array of MRIs; send at most 100 per request.
- Headers: `Authorization: Bearer <api.spaces.skype.com token>`, `x-skypetoken`.
- Response: `{value: [{mri, displayName, email, jobTitle, userPrincipalName, …}]}`.

## Real-time: Trouter `/v4/c` (verified in M4)
1. `wss://{host of regionGtms.calling_trouterUrl}/v4/c?tc={"cv":…,"ua":"TeamsCDL","hr":"","v":"1415/…"}&timeout=40&epid=<uuid>&cor_id=<uuid>&con_num=<ms>_<n>`
   - Header: `Origin: https://teams.microsoft.com`.
   - There's no pre-handshake.
2. The server sends `1::`. Reply with `5:::{"name":"user.authenticate","args":[{"headers":{"X-Ms-Test-User":"False","Authorization":"Bearer <ic3.teams.office.com token>","X-MS-Migration":"True"}}]}`.
3. The server sends `5:1::{"name":"trouter.connected","args":[{id, ccid, url, surl, …}]}`. Then register:
   - Request: `POST regionGtms.calling_registrarUrl` with header `X-Skypetoken`.
   - Body: `{"clientDescription":{"appId":"TeamsCDLWebWorker","aesKey":"","languageId":"en-US","platform":"chrome","templateKey":"TeamsCDLWebWorker_2.7","platformUIVersion":"1415/…"},"registrationId":<epid>,"nodeId":"","transports":{"TROUTER":[{"context":"","path":<surl>,"ttl":3600}]}}`
   - Response: 202.
4. `5:N::{"name":"trouter.message_loss","args":[{droppedIndicators:[…]}]}`: reply `5:K+::{"name":"trouter.processed_message_loss","args":<same>}`, then resync over REST.
5. Pushes arrive as `3:::{"id":…,"method":"POST","url":"/v4/f/…/messaging","headers":{…},"body":"<json>"}`.
   - Acknowledge with `3:::{"id":…,"status":200,"headers":{"MS-CV":…,"trouter-request":…,"trouter-client":"{\"cd\":1}"},"body":""}`.
   - The body is `{"time","type":"EventMessage","resourceType":"NewMessage"|"MessageUpdate"|"ConversationUpdate"|"ThreadUpdate"|"CustomUserProperties"|…,"resourceLink","resource":{…}}`.
   - Verified live 2026-11-02 (`probe listen` while acting in `48:notes`): a new message comes as `NewMessage`; a reaction, an edit and a delete each come as `MessageUpdate` carrying the full message. Only `NewMessage` should notify, move the chat up or mark it unread.
   - For messages, `resource` is the message as chatsvc returns it, plus `conversationLink`.
   - Typing indicators are `NewMessage` events with `messagetype` `Control/Typing` or `Control/ClearTyping`.
6. Ping: `5:N+::{"name":"ping"}`; the server replies `6:::N+["pong"]`. Activity: `5:N+::{"name":"user.activity","args":[{"state":"active","cv":…}]}`.

## Message actions (verified in M5)
- **Get one message:** `GET {chatService}/v1/users/ME/conversations/{conv}/messages/{id}?view=msnp24Equivalent|supportsMessageProperties`.
- **Reactions:**
  - Add: `PUT …/messages/{id}/properties?name=emotions` with `{"emotions":{"key":"like","value":<ms>}}`.
  - Remove: `DELETE` the same URL with `{"emotions":{"key":"like"}}`. Afterwards the key stays in `emotions` with an empty `users` list.
  - `properties.emotions` is an array of `{key, users:[{mri, time, value}]}`. It is sometimes a JSON string instead.
  - Keys (also used as inline emoji `itemid`s), seen in the HARs and Boss's chats (2026-11-02): classic names (`like`, `heart`, `launch` = 🚀, `cwl` = 😂, `yes` = 👍…, about 95 seen); code points in hex plus a name (`1f389_partypopper`, `1f469_200d_1f4bb_womantechnologist`); a `-toneN` skin-tone suffix on either (`yes-tone2` = 👍🏼, tone N is U+1F3FA+N); and `name;{ams object id}` for the organisation's custom emoji (`korial;0-nde-d4-…`). Each key has images at `statics.teams.cdn.office.net/evergreen-assets/personal-expressions/v2/assets/emoticons/{key}/default/{50_f|60_anim_f}.png` (404 for an unknown key). Teams' own key→emoji catalog is below ("Emoji picker catalog"); `chat::reaction_emoji` reads it first, then a small table of keys seen in chats.
  - Hover bar quick reactions (teams2–5 HARs load exactly these images, and Boss's chats confirm the keys): `like` 👍, `heart` ❤️, `laugh` 😆, `think` 🤔, `1f440_eyes` 👀. The 👍 asset is `yes`, but the key sent is `like` (377 `like` vs only toned `yes-toneN` in the cache).
  - Verified live 2026-11-02 in `48:notes`: `angel` (😇, picker only), `1f440_eyes` and `think` were accepted and read back in `emotions`, then removed.
- **Emoji picker catalog (read-only, public CDN, verified 2026-11-02):** `GET https://statics.teams.cdn.office.net/evergreen-assets/personal-expressions/v1/metadata/{emoticonAssetVersion}/{locale}.json` (falls back to `default.json`), no auth. `emoticonAssetVersion` comes from the client's settings (`Messaging.emoticonAssetVersion`; `ec4576179210cde40ce5494513213583` on 2026-11-02, found in the desktop client's cache). Body: `{"categories":[{id,title,emoticons:[{id,description,shortcuts,unicode,keywords,diverse,…}]}]}`, 9 categories (Smilies, Hand gestures, People, Animals, Food, Travel and places, Objects, Activities, Symbols), 1662 emoticons. `id` is the reaction key; when several ids share an emoji, the first is the main one (👍 `like` before `yes`). There are no flags. The web client caches it in localStorage `tmp.emoticonMetaData.{locale}`. `tools/gen_emoji.py` turns it plus Unicode emoji-test.txt and CLDR annotations into `crates/teams-core/src/emoji_data.tsv` (only keys, tabs and order come from Teams; names and keywords are CLDR).
- **Read:** `PUT …/conversations/{conv}/properties?name=consumptionhorizon` with `{"consumptionhorizon":"{msgId};{now_ms};{clientmessageid}"}`.
- **Our own read position (the "Last read" line):** `GET …/users/ME/conversations/{conv}?view=msnp24Equivalent` (skypetoken, `behavioroverride: redirectAs404`) → `properties.consumptionhorizon = "{msgId};{readAtMs};{clientmessageid}"`. Verified live 2026-11-23 for a channel (`19:…@thread.tacv2`); the list `GET …/users/ME/conversations?view=msnp24Equivalent&pageSize=N` carries the same property per conversation. The first message newer than `msgId` that isn't ours is the first unread one. The app reads it once when a chat opens, before its read receipt goes out.
- **Channel reply:** `POST …/conversations/{urlencoded "conv;messageid=root"}/messages`. Replies carry `rootMessageId`.
  - `GET …/messages` sets `rootMessageId` on every channel message (the post's own id for a post). A Trouter `NewMessage` push has `rootMessageId: null`; its thread is only in `conversationLink` (`…/conversations/{conv};messageid={root}`, also for the post itself). Seen live 2026-11-19 (Infra Alarms - Prod: 6 pushed replies cached that way); `Message::thread_root` reads either.
  - Pasted images are `<img itemtype="http://schema.skype.com/AMSImage" src="…/views/imgo" width height>` with the original pixel size (up to 1836×972 there); the full image is `…/views/imgpsh_fullsize`.
- **Mentions:** in the content, `<span itemtype="http://schema.skype.com/Mention" itemscope itemid="{i}">Name</span>`. In the properties, `"mentions"` is a JSON string of `[{"@type":"http://schema.skype.com/Mention","itemid":i,"mri":…,"mentionType":"person"|"channel","displayName":…}]`.
- **AMS upload** (`POST {amsV2}/v1/objects/`, then `PUT …/content/imgpsh`) needs `x-ms-client-version` (with the web client's platform id `1415`), `ms-cv`, `x-ms-migration`, `x-ms-test-user` and a browser User-Agent. Without them the response is 400 "platform id could not be created".

## Save, forward and pin messages (verified live in `48:notes`, 2026-11-19)
Shapes from the web client's code (`saveMessage`, `postForwardMessage`, `createChatPinbarItem` / `deleteChatPinbarItem`), not from the HARs; checked live with `probe act 48:notes save|unsave|pin|unpin|forward`.
- **Save:** add our `star` reaction to the message (the reaction call above; Teams never draws it), then `POST {chatService}/v1/users/ME/conversations/48%3Astarred/messages` with `{"type":"Message","messagetype":<original's>,"contenttype":"Text","content":<original's>,"imdisplayname":…,"clientmessageid":…,"properties":{"starred":{"@type":"http://schema.skype.com/StarredMessage","creatorType":"person","messageId":<id>,"mri":<sender>,"originalComposeTime":…,"parentMessageId":<thread root or id>,"threadId":<conv>}}}`. If the POST fails, the reaction is removed again.
- **Saved list:** `GET …/conversations/48%3Astarred/messages`: the copies, newest first. Unsaved ones are deleted (no `starred` left), or, from old clients, carry `"starred":"{\"key\":\"isDeleted\",\"value\":\"true\"}"`. A copy's `imdisplayname` is whoever saved it; the sender is `starred.mri`.
- **Unsave:** remove the `star` reaction, then `DELETE` the copies in `48:starred` whose `starred.threadId`/`messageId` match.
- **Forward:** `POST {chatService}/v1/users/ME/conversations/{source conv}/messages/forward` with `{"targetThreadIds":[<conv>],"messageIds":[<id>],"additionalMessage":<a normal send body with our note; no "files" property: 400 "Files property is not allowed in forward message addtional content.">,"templateId":"basic_forward_message_template"}`. Reply: `[{"statusCode":200,"threadId":…,"messageId":…}]` per target (`48:notes` answers with `19:teamsstream_notes_{oid}@thread.v2`). The new message is our note followed by `<blockquote itemtype="http://schema.skype.com/Forward">` with the original, and `properties.originalMessageContext` / `forwardTemplateId`. A plain send with `originalMessageContext` is refused (400, "not allowed in send message request").
- **Pinned messages (chats):** `GET {chatSvcAggAfd}/api/v1/chats/{conv}/pinbar` (bearer for chatsvcagg plus `x-skypetoken`): `{"pinBarId":…,"children":[{"pinBarItemId","type":"pinmsg"|tab…,"pinnedMessageProperties":{"messageId","rootMessageId","pinnedDateTime":<ms, string or number>}}]}`. Pin: `POST` the same URL with `{"pinbarId","pinbarItemType":"pinmsg","pinbarItemId":<message id>,"pinbarOperation":"add","pinbarParentItemId":"","pinbarItemPosition":<children count>,"pinnedMessageProperties":{"messageId","rootMessageId"}}`; unpin: `DELETE` with the item's `pinbarItemId` and `"pinbarOperation":"remove"`. Pins are for everyone in the chat; only tried in `48:notes`.

## Presence (UPS, verified in M6)
- Base `regionGtms.presenceUPS` (`https://teams.microsoft.com/ups/{geo}`). Headers:
  - `Authorization: Bearer <presence.teams.microsoft.com token>`, `x-skypetoken`
  - `x-ms-client-user-agent: Teams-V2-Web`, `x-ms-client-type: cdlworker`
  - `x-ms-endpoint-id: <epid>`, `x-ms-client-version: 1415/…`, `x-ms-client-caller`, `x-ms-correlation-id`
- `PUT /v1/me/endpoints/` with `{"id":<epid>,"availability":"Available","activity":"Available","activityReporting":"Transport","deviceType":"Desktop"}`: reports this endpoint as active, or away.
- `PUT /v1/me/forceavailability/` with `{"availability":"Busy"|"DoNotDisturb"|"BeRightBack"|"Away"|"Offline"|"Available"}`: sets your status. **Reset** ("Reset status") is the same `PUT` with no body: the web bundle's `setMyStatus` builder always uses `PUT` and only drops the body (`presence-service` chunk, 2026-11-05). `DELETE` the same path returns 401 `{"substatuscode":{"value":40102}}`. The bundle also checks the body before sending: `Offline` ("Appear offline") goes with `"activity":"OffWork"`, and the other statuses go without an activity.
- `POST /v1/presence/getpresence/` with `[{"mri":…,"source":"ups"}]`.
- `POST /v1/pubsub/subscriptions/{epid}` with `{"trouterUri":"{surl}unifiedPresenceService","shouldPurgePreviousSubscriptions":bool,"subscriptionsToAdd":[{"mri":…,"source":"ups"}],"subscriptionsToRemove":[]}`.
  - A snapshot arrives right away as a Trouter push to `/v4/f/…/unifiedPresenceService`.
  - Body: `{"presence":[{"mri","etag","source","presence":{"availability","activity","lastActiveTime","calendarData":{"isOutOfOffice"},"deviceType",…}}],"isSnapshot":bool}`.

## Chat list folders (CSA)
- The `conversationFolders.conversationFolders[]` field in the CSA `teams/users/me` response has `{name, folderType: Favorites|RecentChats|TeamsAndChannels|…, sortType, conversationFolderItems:[{conversationId, threadType: chat|meeting|topic|space|streamofnotes}]}`.
  - Favorites holds the pinned items in the user's order.
  - RecentChats has no items: it is dynamic and means every chat by recency.
- CSA's `hidden` flag is set on every 1:1 chat, so it isn't the chat-list visibility the new client uses.

## Quoted reply (chats, verified)
- Content: `<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="{msgId}"><strong itemprop="mri" itemid="8:orgid:{sender}">{Name}</strong><span itemprop="time" itemid="{msgId}"></span><p itemprop="preview">{text}</p></blockquote>`, then the reply HTML.
- Properties: `qtdMsgs` set to the JSON string of `[{"messageId":<id>,"sender":"8:orgid:…","time":<id>,"message":null,"validationResult":"Valid","sharedRefId":null,"replyChainId":null}]`. The server then sets `hasValidMsgReferences`.
- Received quotes (cache, 2026-11-19): the official client can send a literal `Display Name` in the `<strong itemprop="mri">`, so show the name known for its `itemid` MRI. The `time` span's `itemid` is the quoted message's time in ms (Teams shows it as `19/11/2026 11:29`).

## Code blocks in messages (cache, 2026-11-19)
- `<p itemtype="http://schema.skype.com/CodeBlockEditor" id="x_codeBlockEditor-…">&nbsp;</p>` (an editor marker, dropped) then `<pre class="language-scss language-was-auto-selected" itemid="codeBlockEditor-…"><code>…</code></pre>`.
- Inside `<code>`: lines split by `<br>`, spaces as `&nbsp;`, and the sender's highlight.js colouring as `<span class="hljs-keyword|string|comment|…">`. Teams shows the language in the block header ("SCSS").

## Profile pictures (verified)
`GET {regionGtms.middleTier}/beta/users/{my oid}/profilepicturev2/{mri}?displayname={name}&size=HR64x64|HR96x96` with Bearer (spaces token) and `x-skypetoken`. Returns `image/jpeg`.

## Chat management (verified in M7)
- **Pin / unpin:**
  - Request: `POST {chatSvcAggAfd}/api/v1/teams/users/me/conversationFolders?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true`
  - Body: `{"folderHierarchyVersion":<current>,"supportsAdditionalSystemGeneratedFolders":true,"supportsSliceItems":true,"actions":[{"action":"AddItem"|"RemoveItem","folderId":"<…~Favorites>","itemId":<conv>}]}`
  - The response is the updated folder set with a new `folderHierarchyVersion`.
- **Mute:** `PUT {chatService}/v1/users/ME/conversations/{conv}/properties?name=alerts` with `{"alerts":"false"}` (mute) or `"true"` (unmute).
- **Mark unread:** `PUT …/properties?name=consumptionHorizonBookmark` with `{"consumptionHorizonBookmark":"{msgId};{now};{clientmessageid}"}`. To clear it: `"0;{now};0"`.
- **Mark all read:** `PATCH {chatService}/v1/users/ME/conversations` with `{"conversations":[{"id":…,"properties":{"consumptionhorizon":"{msgId};{now};{clientId}"}}…]}`. Returns 202.
- **Hide / Unhide** (verified live 2026-11-19, per-user, restored): hide is `PUT …/properties?name=unpinnedTime` with `{"unpinnedTime":<now ms>}` (a number). Unhide is `DELETE …/properties?name=unpinnedTime` **with a body** (`{"unpinnedTime":""}`; without one the server answers 400 "The properties field is required"); the property is then gone, as before. CSA reports it as `unpinnedTime` and `hiddenTime` (RFC 3339); CSA's own `hidden` flag stays `false` and is unrelated (it is `true` on most 1:1 and many active group chats). A hidden chat comes back when a message newer than `hiddenTime` arrives (`csa::Chat::hidden_by_me`).
- **Delete chat** (`teams3.har`, not implemented): `unpinnedTime` plus `PUT …/properties?name=historyHiddenTime` with `{"historyHiddenTime":"<same ms>"}` (a string), which also hides the history up to then. Not reversible, never tried live.
- **Rename group chat** (not verified live, not in the HARs; skypeweb/purple-teams shape): `PUT {chatService}/v1/threads/{conv}/properties?name=topic` with `{"topic":"<name>"}`. Everyone sees it.
- **Add / remove member, leave** (not verified live, not in the HARs; skypeweb shape): add `PUT {chatService}/v1/threads/{conv}/members/{mri}` with `{"role":"User"}`; remove `DELETE …/threads/{conv}/members/{mri}`; leave = remove ourselves (`8:orgid:{me}`). The web client's GraphQL names (`addMembersToConversation` with `shareHistoryTime`, `removeMemberFromConversation`, `leaveChat`) are in the `teams3.har` bundle, but its chat-service code that issues the REST calls was not captured.
- `PUT /v1/users/ME/properties?name=appConsumptionHorizon` with `{"appConsumptionHorizon":"{\"chat\":<ms>,\"channel\":<ms>,…}"}` (app-level badge horizon).

## Search (Substrate, verified)
- Auth: Bearer `https://substrate.office.com/.default`.
- Headers: `x-anchormailbox: Oid:{oid}@{tid}`, `x-routingparameter-sessionkey: OID:{oid}@{tid}`, `x-client-version: T2.1`, `client-request-id`.
- **Messages:** `POST https://substrate.office.com/searchservice/api/v2/query`
  - Body: `{"EntityRequests":[{"entityType":"Message","contentSources":["Teams"],"propertySet":"Optimized","query":{"queryString":"NOT (isClientSoftDeleted:TRUE) AND <q>","displayQueryString":"<q>"},"size":N,"from":0}],"cvid","logicalId","scenario":{"Name":"powerbar",…}}`
  - Results are at `EntitySets[].ResultSets[].Results[]`:
    - `HitHighlightedSummary` (hits wrapped in `<c0>`)
    - `Source.ClientThreadId` (conversation), `Source.InternetMessageId` (message id)
      - `InternetMessageId` **is the chatsvc message id** (the 13-digit arrival ms), so a hit can be located in `/messages` history directly. Checked in `teams4.har` (all hits) and live (2026-11-02: opening hits found them in the paged history).
      - Channel replies: `Extensions.SkypeSpaces_ConversationPost_Extension_ParentMessageId` is the thread root (equal to `InternetMessageId` for posts and chat messages), and `ClientConversationId` is `{thread};messageid={root}`.
    - `Source.From.EmailAddress.Name`, `Source.DateTimeSent`
    - `Source.TeamName` / `ChannelName` / `ConversationTopic` / `DisplayTo`
- **People:** `POST https://substrate.office.com/search/api/v1/suggestions?scenario=peoplepicker.newChat`
  - Body: `{"EntityRequests":[{"Query":{"QueryString":<q>},"EntityType":"People","Size":N,"Provenances":["Mailbox","Directory"]}],"Scenario":{"Name":"peoplepicker.newChat"},…}`
  - Results: `Groups[].Suggestions[]` with `MRI`, `DisplayName`, `EmailAddresses[]`, `UserPrincipalName`.

## Pictures (verified)
- **Group chat:** `GET {middleTier}/beta/users/{me}/mergedProfilePicturev2?usersInfo=[{"userId":<mri>,"displayName":…}…]&size=HR64x64` (up to 3 users), returns JPEG.
- **Team:** `GET {middleTier}/beta/users/{me}/profilepicturev2/teams/{groupId}?etag=&displayName=…` returns JPEG.

## Sections (CSA conversation folders, verified in M7)
- Every change is a request to `{chatSvcAggAfd}/api/v1/teams/users/me/conversationFolders[/{folderId}]?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true`. The body includes `"folderHierarchyVersion":<current>,"supportsAdditionalSystemGeneratedFolders":true,"supportsSliceItems":true` plus:

| Change | Method and body |
|---|---|
| Create | `POST` `{"folderName":"…","actions":[{"action":"AddFolder"}]}` |
| Rename | `PUT …/{id}` `{"folderName":"…","emojiMetadataId":""}` |
| Delete | `DELETE …/{id}` with no other fields. The folder stays in later responses with `"isDeleted":true`. |
| Move | `POST` `{"actions":[{"action":"AddItem","folderId":to,"itemId":conv},{"action":"RemoveItem","folderId":from,"itemId":conv}]}`. An item can be in only **one** folder; otherwise `ConversationAlreadyLinkedWithFolder`. |
| Reorder | `POST` `{"actions":[{"action":"ReorderItems","folderId":id,"newItemsOrder":[…all item ids…]}]}` |
| Collapse | `PUT …/{id}` `{"isExpanded":false}` (synced across clients) |

- Responses may hold **only the changed folders**, so merge them by id and keep the new `folderHierarchyVersion`. Errors can arrive as HTTP 200 with an `error` object.
- Folder types: `Favorites`, `RecentChats` (dynamic), `TeamsAndChannels` (dynamic), `UserCreated`.

## Channel notifications (NSS, verified)
- `GET` or `POST {base}/api/nss/{geo}/v1/me/notificationSettings/team/{teamId}/channel/{channelId}?threadTenantId={tid}`
  - Headers: Bearer (spaces token) and `x-skypetoken`.
  - Body: `{"allNewPosts":"BannerAndFeed"|"Feed"|"Off","includeReplies":bool,"channelMentions":"BannerAndFeed"|"Feed"|"Off"}`.
  - `GET` returning `{}` means the defaults: Off / false / BannerAndFeed.
- Chat "Manage notifications" produced no NSS call in the capture; chats use the `alerts` (mute) property.

## Teams and channels (2026-11-19)
- Sidebar (CSA `teams[]`): `accessType` (1 private, 3 public), `memberRoleString` (`admin` = owner, `user`), `membershipSummary.totalMemberCount`. Per channel: `channelType` 0 standard, 1 private; a **shared** channel also came as `channelType: 1` with `isShared: true` (live), so `isShared` wins. `isMember` false means hidden by the user for a standard channel, and not a member for a private or shared one; General is always shown. Graph `membershipType` says `unknownFutureValue` for the shared one on v1.0.
- Channel files (Graph, the FOCI Graph token; verified live, read-only):
  - `GET https://graph.microsoft.com/v1.0/teams/{groupId}/channels/{channelId}/filesFolder`: the channel's root `driveItem` (`parentReference.driveId`, `webUrl`). Private and shared channels have their own SharePoint site.
  - `GET /v1.0/drives/{driveId}/items/{itemId}/children?$select=…&$top=200`, paged by `@odata.nextLink`. `lastModifiedBy.user.displayName`, else `.application.displayName`.
  - `GET /v1.0/drives/{driveId}/items/{itemId}/content`: 302 to a pre-authenticated SharePoint URL (the bearer isn't forwarded). Download not run live (it would only be a GET; untested).
- Channel and team members: `GET /v1.0/teams/{groupId}/channels/{channelId}/members` (`displayName`, `userId`, `roles` `owner`/`guest`). A team's are its General channel's. Verified live.
- Join a team (middle tier, `{middleTier}/beta/...`, Bearer skype-audience token + `x-skypetoken`; taken from the official client's bundle, **not** in the HARs):
  - `GET /beta/teams/suggested?accessType=All&enableFallback=true` → `{"value":[{groupId, displayName, description, accessType: "Public"|"Private", membersCount, relevantMembers}]}`. Verified live.
  - `GET /beta/teams/find?keywords={q}&accessType=All&enableKeywordSearch=false&top=100&skipToken=` → same cards without `membersCount`. Verified live.
  - `POST /beta/teams/joinRequest/{groupId}` (no body): joins a public team, asks to join a private one. **Not run live.**
  - `POST /beta/teams/joinByCode?restrictJoinToPublicTeam=false`, body the code as a JSON string → `{skypeThreadId, siteInfo, isTeamOwnerApprovalRequired}`. **Not run live.**
- Leave team: `PUT /beta/teams/{teamThreadId}/members`, body `{"userMri":"8:orgid:{me}","updateType":"DemotedAndLeft","groupId":"{groupId}"}`. From the bundle; **not run live**.

## Search tabs (Substrate)
- The suggestions dropdown uses `POST /search/api/v1/suggestions` (scenario `powerbar`), with EntityRequests for People, File, Chat, Team, Channel, Text, Message, Event and App.
- Each results tab is `POST /searchservice/api/v2/query`, scenario `powerbar`, with the `QueryType` dimension set to All / Messages / Files / People / TeamsAndChannels / GroupChats / Meetings / Images:

| Tab | Entity requests |
|---|---|
| Messages | `Message` (Teams) |
| Files | `File` with contentSources `OneDriveBusiness`, `SharePoint`, `Exchange`. Hits: `Source.FileName`, `Path`, `DefaultEncodingUrl`, `ModifiedBy`, `LastModifiedTime`, `SiteName`, `FileType`. |
| People | `People` |
| Channels | `TeamsChannel` |
| Group chats | `Chat` |
| Images | `Message` + `File` with image filters |

## Read receipts of other members (verified 2026-11-02)
- `GET {chatService}/v1/threads/{urlencoded conv}/consumptionhorizons` (skypetoken, `behavioroverride: redirectAs404`) returns `{"id", "version", "consumptionhorizons":[{"id": mri, "consumptionhorizon": "{msgId};{readAtMs};{clientmessageid}", "messageVisibilityTime"}]}`, one entry per member, ourselves included.
- A member has seen message X when the first field (a message id, i.e. its arrival ms) is `>= X`.
- Works for 1:1 and group chats. The web client only asks for 1:1 chats and group chats up to `maxRosterSizeInGroupChatChatServiceLimit` members (Teams: 20). It does not ask for channels.
- No push seen: in `teams2.har` and `teams3.har` the web client re-fetches this endpoint about every 10 s while a 1:1 chat is open. Live, our own horizon PUT on `48:notes` produced no Trouter push either. Whether another member's read is pushed is **not verified**, because no one read a message during the listen window.
- Push: Trouter delivers `ThreadActivity/MemberConsumptionHorizonUpdate` (`NewMessage`, no `id`, see above). The app re-fetches this endpoint for the open chat when one arrives, and keeps a 20 s re-fetch while the window is in front, since a push for another member's read is still **not verified** (none arrived during the 2026-11-25 test).
- What Teams draws (2026-11-25, Boss's screenshot): at the right edge of our own messages, an eye ("Seen") on the newest of ours that every other member has read (a 1:1: the other person; a group: the slowest reader), and a circled check ("Sent") on our newest message while it isn't read. One of each at most.
- Turning them off (2026-11-25, live): the tenant's messaging policy `POST {middleTier}/beta/users/effectivePolicies` `["teamsMessagingPolicy"]` → `value.readReceiptsEnabledType` (`Everyone` here; `None` = off for all; `UserPreference` = each user's own setting). The user's setting is `GET {chatService}/v1/users/ME/properties` → `readReceiptsEnabled: "true"|"false"` (Teams makes it mutual: off = you see none either). With receipts off, the app shows only "Sent".

## Composer extras: policy, GIFs, stickers, group mentions, translation (2026-11-19)
`crates/teams-core/src/funstuff.rs`. The GIF, policy and translation calls are not in the HAR captures; their shapes were verified live with the probe (`policy`, `gifs <q>`, `translate`, `sendfun`). Tag cards are in `teams3.har`.
- **Messaging policy:** `POST {middleTier}/beta/users/effectivePolicies` with body `["teamsMessagingPolicy"]` and the middle-tier headers (bearer Skype scope, `x-skypetoken`, `x-ms-client-type: cdlworker`). Response `teamsMessagingPolicy.value` has `allowGiphy`, `giphyRatingType` (`Strict`→`y`, `Moderate`→`g`, `NoRestriction`→`pg-13`), `allowStickers`, `allowUserTranslation`. Boss's tenant: all three allowed, `Moderate`. The app hides the GIF/sticker button and the Translate action for whatever the policy turns off (and until it has loaded).
- **GIF search (Giphy through Teams' input extension):** `POST {middleTier}/beta/commands/com.microsoft.teamspace.inputextension.giphy/execute?version=1.0`, body `[{"name":"query","value":<lowercased>},{"name":"rating","value":"g"},{"name":"limit","value":"27"},{"name":"lang","value":"en"}]`. Response `result[].result[]`: `composeValue` is the GIF URL (`media*.giphy.com/.../giphy.gif`), `fieldValues[]` holds `title`, `previewImageFW` (200 px wide preview), `width`, `height`. Read-only.
- **GIF message:** plain HTML in a normal send: `<img src="{gif}" width="{w}" height="{h}" alt="{title} (GIF Image)" style="height:auto; margin-top:4px; max-width:100%">`, at most 250 px high. Sent live to `48:notes` and deleted.
- **Stickers:** a fixed catalog (`stickers.tsv`, from Teams' `stickerUrlConfig`, `cdnVersion` 5): `https://statics.teams.cdn.office.net/evergreen-assets/stickerassets/{pack}-250x250[/en-us for Clippy]/{file}?v=5`. Message: `<img src="{url}" height="180" alt="{name}" width="180" itemtype="http://schema.skype.com/Sticker">`. Sent live to `48:notes` and deleted.
- **Group mentions** (shapes from real messages in the cache; we don't post in shared chats, so our sends of these are **not verified live**): the same `<span itemtype="http://schema.skype.com/Mention" itemscope itemid="{i}">` span and `properties.mentions` entry as a person, with:
  - `@team`: `mentionType: "team"`, `mri` = the team id (its General channel's thread id), `displayName` = team name.
  - `@channel`: `mentionType: "channel"`, `mri` = the channel's thread id, `displayName` = channel name.
  - `@tag`: `mentionType: "tag"`, `mri` = the tag id (e.g. `tAuxQPpzz`), `displayName` = tag name.
  - `@Everyone` (group chats): `mentionType: "everyone"`, `mri` = the chat id, `displayName: "Everyone"`.
- **Tags of a team:** `GET {chatSvcAggAfd}/api/v1/teams/users/me/teams/tagCards?tagType=any&pageSize=500` (CSA bearer + `x-skypetoken`). Response `teamTagCards[]`: `teamId`, `teamName`, `tagCards[]` with `tagId`, `tagName`, `tagDescription`, `memberIds`, `memberCount`, `tagType`. Verified live (read-only).
- **Translation:** messages carry `properties.languageStamp` = `languages=fr:100;nl:66;...;length:44;&detector=Bling` (top language first); Teams offers Translate when the top one isn't the user's. `POST {chatSvcAggAfd}/api/v1/chats/{conv}/messages/languages/{to}` (channels: `/api/v1/teams/{teamId}/channels/{channelId}/{postId}/messages/languages/{to}`), CSA bearer, `x-skypetoken`, `x-ms-use-acs-translation: true`, `x-ms-on-demand-translation: true`, body `[{"id":"<message id>"}]`. Response `[{"id","version","resultCode":"Success","translatedContent":"<p dir=\"ltr\">…</p>","translatedSubject","detectedLanguage":{"languageId","score"}}]`; a quote stays in the translated HTML. Nothing is stored server-side (read-only). Chat route verified live; the channel route is **not verified** (no foreign-language channel message found in the cache).

## Deep links (no endpoint; parsed client-side, 2026-11-19)
- Hosts `teams.microsoft.com` and `teams.cloud.microsoft` (the new one, seen in Workflows posts). `teams.live.com` is consumer Teams, another account: left to the browser.
- `/l/message/{conv}/{msgId}?tenantId&groupId&parentMessageId&teamName&channelName&createdTime`: `conv` plain or percent-encoded. In a channel `parentMessageId` is the post (equal to `msgId` for a post, different for a reply); we only need `msgId`, since a jump to a reply expands its thread.
- Teams' own "Copy link" (cache, 2026-11-24): the conversation id is left unencoded; a chat's message link carries only `?context=%7B%22contextType%22%3A%22chat%22%7D`, a channel's `tenantId, groupId, parentMessageId, teamName, channelName, createdTime` (= the message id). The pasteboard gets the URL as text and `<meta charset='utf-8'><div itemprop="teams-copy-link"><a href="URL">Sender: text</a></div>` as HTML; pasted and sent, the message is `<p><a href="URL" rel="noreferrer noopener" title="URL" target="_blank">Sender: text</a></p>` (client-side; no card or `properties.links` entry). The text is "Sender: " + the post's subject or its plain text, cut at 82 characters plus "...", then " | Channel" for a channel link ("<Sender> message" for a card).
- `/l/chat/{conv}/0?tenantId`, `/l/channel/{channelId}/{name}?groupId&tenantId`, `/l/team/{generalChannelId}/conversations?groupId&tenantId`: the conversation. `/l/chat/0/0?users=…` (new chat) has no conversation id.
- `/l/meetup-join/...`: the meeting join flow (Calling and meetings).
- Parley (`app/src/links.rs` `target`) opens these in-app when the conversation is in the chat list or sidebar, else in the browser.

## Calling and meetings (M8 recon 2026-11-03, captures 2026-11-04)
Full notes, sequences and the capture checklist are in `docs/calling.md`. Seen on the wire in Boss's web-client captures (2026-11-04: HARs a–c and the netlog of capture d; not called by us):
- **Meet now:** `POST {middleTier}/beta/me/calendarEvents/privateMeeting/schedulingService/create` with `{"meetingType":"MeetNow","isStreamEnabled":false,"subject":…,"unhideChatThread":true}`. It returns 201 with `value{groupContext.threadId (19:meeting_…), links{join, shortJoinUrl (/meet/<meetingCode>?p=<passcode>)}, meetingUrl, expiryTime}`. After joining, the web client sets `PUT {chatService}/v1/threads/{thread}/properties?name=topic` (`{"topic":…}`) and `?name=meeting` (`{"meeting":"<JSON string>"}`), plus `PUT …/users/ME/conversations/{thread}/properties?name=alerts` (`{"alerts":"true"}`).
- **Finding a meeting chat again (read-only, verified 2026-11-04, used by `probe call dev-meeting-restore`):** `GET {chatService}/v1/users/ME/conversations?view=msnp24Equivalent&pageSize=200` (skypetoken) lists conversations newest first; a meeting chat has `threadProperties{threadType:"meeting", topic, productThreadType:"Meeting", isCreator}`. A Meet now's chat is **not** in the CSA sidebar (`/api/v3/teams/users/me`) until it has messages. `GET {chatService}/v1/threads/{urlencoded thread}` returns `{id, type, members, properties, …}`; `properties.meeting` is a JSON string with `subject`, `meetingType:"MeetNow"`, `organizerId`, `tenantId`, `meetingJoinUrl` and `meetingData` (null for a Meet now: no meeting code or passcode there).
- **Calling signaling:** `POST regionGtms.calling_conversationServiceUrl` (epconv), then server links on `api.flightproxy.teams.microsoft.com/api/v2/ep/{conv,cc,broker}-…skype.com/…`. All take `X-Skypetoken` plus `X-Microsoft-Skype-Client`, `X-Microsoft-Skype-Chain-ID`, `X-Microsoft-Skype-Message-ID`, `X-MS-Migration: True` and `MS-Teams-Ring/Region/Partition`.
- **Callbacks:** these are Trouter POSTs to `<surl>callAgent/<session>/<8hex>/{call|conversation}/<kind>/` on a calling-only Trouter connection (`/v4/c?…&dom=teams.cloud.microsoft`). Large bodies are base64 gzip (`X-Microsoft-Skype-Content-Encoding: gzip`). The SDP answer and the cc links arrive in `call/acceptance`, and the acknowledgement is the Trouter reply body. Root-path pushes `{evt:115|116, cp:<base64 gzip>}` signal "active call started / no active calls".
- **Calling Trouter (startup netlog, used by us since M9):** a second `/v4/c` socket with `tc.ua:"SkypeSpaces"` and its own `epid`, registered with the same registrar body as chat but `appId:"SkypeSpacesWeb"`, `templateKey:"SkypeSpacesWeb_2.6"`. `DELETE {calling_registrarUrl}/{epid}` removes a registration (used by `probe call` on exit).
- **TRAP (TURN credentials, startup netlog, not called by us yet):** `GET https://teams.cloud.microsoft/trap/tokens` with `X-Skypetoken` and `api-version: 2` → `{"tokens":[{"realm":"\"rtcmedia\"","username","password"}],"expires":604800}`. The URL comes from ECS `MDN_TRAP.Service.tokenUrl` (`config.teams.microsoft.com/config/v1/Skype/1415_1.0.0.0`).
- **Presence during a call:** `PUT {ups}/v1/me/endpoints/` with `Busy`/`InACall`, `DoNotDisturb`/`Presenting` while sharing, and `Available` after leaving (`deviceType:"Web"` there).

Verified live by us (read-only), the call history:
- `GET {chatService}/v1/users/ME/conversations/48:calllogs/messages?view=msnp24Equivalent&pageSize=N` (skypetoken) returns ordinary messages with `messagetype:"Text"` and `s2spartnername:"concore_gvc"`. The content is `Call Logs for Call <callId>`.
- The record is a JSON string in `properties["call-log"]`, with fields `startTime`, `connectTime`, `endTime`, `callDirection` (incoming|outgoing), `callType` (twoParty|multiParty), `callState`, `originatorParticipant`, `targetParticipant`, `participantList`, `callId` and `threadId`.
- Calling hosts come from `regionGtms` `calling_*`. Signaling enters through `calling_conversationServiceUrl` (flightproxy `epconv`); everything after that follows server-returned links.

Verified live by us (M9, 2026-11-04, `probe call meetnow|echo`, alone, no media; `crates/teams-core/src/calling.rs`, details in `docs/calling.md` §12):
- `POST {middleTier}/beta/me/calendarEvents/privateMeeting/schedulingService/create` (Bearer `api.spaces.skype.com` + `x-skypetoken`) → 201.
- `POST epconv` (meeting body, or the test-call body with the offer) → 201 with `conversationController` and links; then `POST conversationController` (join + offer) → 200.
- Headers `X-Skypetoken`, `X-Microsoft-Skype-Client`, `X-Microsoft-Skype-Chain-ID`, `X-Microsoft-Skype-Message-ID`, `X-MS-Migration` are enough; no `MS-Teams-Ring/Region/Partition` needed.
- Callbacks on the calling socket: `conversationUpdate`, `call/acceptance` (ack = Trouter reply body), `call/end`.
- `links.updateEndpointState` (mute/unmute) → 200, `callAcceptance.links.callLeg` keepalive → 200, `links.addParticipantAndModality` (echo bot) → 202, `links.getAllParticipants` (POST `{from}`) → `{"participants":[…]}`, `links.leave` → 204, broker `links.subscribe` → 202.
- **Lobby (2026-11-05, bundle only, `docs/calling.md` §20):** organiser `POST links.admit` `{participants{from, to:[{id, displayName}]}, links{admitSuccess, admitFailure}}` and `POST links.admitAll` `{participants{from}, links{admitAllStatus}, operationId}`; callbacks `conversation/admitParticipantSuccess|admitParticipantFailure|admitAllStatus`. Waiting endpoints carry `lobby` instead of `call` in `rosterUpdate`; an attendee put in the lobby gets `callAcceptance.controllerName: "lobby"`; a rejection is `call/end` `subCode` 5854 (denied) / 5855 (timed out). The links are live in the dev meeting; nobody has been admitted by us yet.
- **Video in (2026-11-04, `docs/calling.md` §16):** remote cameras and shares are requested with an MCP `sr` message on the SCTP data channel (`main-channel`, after `syn`/`ack`), not over HTTP: `POST callAcceptance.links.applyChannelParameters` with a `controlVideoStreaming` media parameter, and the legacy `POST callAcceptance.links.controlVideoStreaming`, answer 2xx but the MP sends nothing.
- Without media we are **not** in the roster (`getAllParticipants` empty, no `rosterUpdate`); the MP kept the media-less call for 120 s.
- **MCP `dsh` (2026-11-04, `docs/calling.md` §18):** the MP's dominant speaker history, MP → client whenever it changes (we list `dsh` in our `syn`): `{"type":"dsh","history":[1266,840]}`, roster audio `sourceId`s, newest first, from the MP's own voice detection (a tone beats silence). Our talking ring follows `history[0]` while it is in the audio CSRCs. MCP `bwe` `{"type":"bwe","bw":…,"video_bw":…}`: the MP's estimate of our downlink, rising once video is forwarded.
- **`call/controlVideoStreaming` for our share (2026-11-04, §18):** the MP also sends it for our share's `sourceId` (`max-br=343;max-fps=1500;max-fs=8160;…`, sometimes without `ssrc`/`sequence-number`); requests are routed by `sourceId` (camera or share).
- **MCP `vdclc` and our share (2026-11-04, `docs/calling.md` §19):** `vdclc` (`{"type":"vdclc","sourceId":N,"fmtParamsList":["max-fs=…;max-fps=…;max-br=…;…"]}`, MP → sender, no reply) is the same request as the HTTP callback; we list `vdclc` in our `syn` and handle it, but live the MP kept using the HTTP callback for our share. Like the web client we send nothing on mid 11 until the first request, then use its `max-br` × 1200 in full (10 of 10 moving shares forwarded).


Verified live by us (raise hand and reactions, 2026-11-05, `probe call meetnow --hand-react` and the app in the dev meeting, our own endpoints only; details in `docs/calling.md` §22):
- Raise hand: `POST links.publishState` `{"from":<me>,"publishedState":{"content":{"skinTone":0},"level":"user","stateType":"raiseHands","sequenceNumber":n}}` → 200 `{"publishStateResponse":{"typeRank":<n>,"stateId":"<uuid>"}}`. Lower: `POST links.removeState` `{"from":<me>,"sequenceNumber":n+1,"scope":"specified","stateIds":["<stateId>"]}` → 200. One `sequenceNumber` counter for both.
- Everyone sees it in `rosterUpdate`: participant-level (per user, not per endpoint) `publishedStates:[{"typeRank":…,"stateType":"raiseHands","content":{"skinTone":0},"stateId":…}]`; the key is absent once lowered. `typeRank` orders the hands by time of raising.
- Reaction: `POST links.sendMessage` `{"from":<me>,"messageContent":[{"operationId":<uuid>,"payload":{"values":[{"id":<uuid>,"name":"like|heart|applause|laugh|surprised","count":1,"attributes":{"skinTone":0}}]},"scope":"all","to":[],"type":"Reaction"}]}` → 202. Every endpoint, the sender's included, gets `<cb>/conversation/receiveMessage/` `{"from":{"id","endpointId",…},"type":"Reaction","payload":{"values":[{"name","count","attributes"}]},"operationId"}`.

Verified live by us (camera out, 2026-11-04, `probe call meetnow --camera N` and the app, synthetic camera; details in `docs/calling.md` §17):
- Camera on: `POST callAcceptance.links.applyChannelParameters` (cc `mcProxy`) `{"applyChannelParameters":{"multiChannelParameter":{"mids":["1"],"mediaParameter":"{\"maxVideoSendCapabilities\":{\"caps\":{\"max-width\":1280,\"max-height\":1280,\"max-fps\":30,\"max-streams\":1,\"max-layers\":1,\"sequence-number\":n}}}"}}}` → 202, then `POST callAcceptance.links.updateMediaDescriptions` with mid 1 `{direction:"sendrecv", label:"main-video"}`, mids 2–6 and 11 `recvonly`, `negotiationTag:"<participantId>;v_<N>"` → 200 `{code:0}`. Camera off: the same list with mid 1 `recvonly`, no label, same tag. Our roster stream `video` (`sourceId` = mid 1's `x-source-streamid`) flips `sendrecv`/`recvonly` within 50 ms.
- **The MP asks before it forwards:** once a viewer subscribes to our camera, it POSTs `<cb>/call/controlVideoStreaming/` (Trouter, the link we give in `clientContentForMediaController` and the acceptance ack; we have no data channel, so no MCP `vdclc`) with `{"controlVideoStreaming":{"controlInfo":[{"control":0,"sourceId":202,"fmtParams":"KeyFrame=1;max-br=397;max-fps=3000.000000;max-fs=920;max-mbps=27600;rid=1;sequence-number=0;ssrc=<ours>;profile-level-id=42C02A;packetization-mode=1","fmtParamsList":[…]}]}}`. It re-sends it whenever the viewer's tile size changes (seen: `max-fs` 240 / 920 / 3600, `max-fps` 750–3000, `max-br` 16–1106). Frames larger than `max-fs` are not forwarded. Our reply is the generic Trouter 200. **A changed request means "send a keyframe"** unless it says `KeyFrame=0` (2026-11-06, docs/calling.md §26): the MP never sends `KeyFrame=1` for a share, and starts a late subscriber only from the keyframe that its new request to the sender brings.
- RTP: H.264 PT 107 on mid 1 with the RID header extension (`urn:ietf:params:rtp-hdrext:sdes:rtp-stream-id`, id 10, value `"1"`); the answer echoes extmaps 10/11 only when the offer has them.