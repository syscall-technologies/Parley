# Plan: Parley, a native Rust Microsoft Teams client (repo folder still `msteams-rework`)

## Context
The official Teams desktop app is heavy, sends a lot of telemetry, and uses huge amounts of CPU during screenshare.

**Goal: a full drop-in replacement for the official Teams desktop client.** It must have feature parity, so you can uninstall Teams and do everything you do today in this app: chat, channels, calendar, meetings, calls, screenshare, files, notifications. It is better because it is native Rust, light, fast and free of telemetry. Those are not reasons to cut features. Any feature that can't reach parity gets flagged explicitly; it is never quietly dropped.

It mimics the official client's layout and behaviour so it feels familiar from day one, and is built in this order:
- work account login, exactly like Teams
- chat
- meetings and screenshare

Platforms come in this order: macOS, then Linux, then Windows. The GUI is native from day one, using **gpui** (Zed's GPU UI framework). The project will be open-sourced later.

The project directory `/Users/seb/Syscall-Technologies/msteams-rework` is empty, and Rust 1.94 is installed.

The first deliverables when execution starts are `plan.md` (this plan, as steps with checkboxes) and `progress.md` (dated log of done, in progress, blocked and findings), both in the project root. Every work session ends with an update to `progress.md`.

## Protocol knowledge we build on (researched, needs confirming against our own captures)
Teams uses internal APIs, not Graph. Three open-source projects document them:
- **purple-teams** (C, GPL)
- **mautrix-teams** (Go, AGPL). It already does calls and screenshare with its own media stack.
- **ic3-teams** (Rust, MIT/Apache, v0.1 released 2026-10-26)

How we use them:
- We read them for reference only and write our own code. The AGPL/GPL code is not copied, so our license stays free.
- ic3 is the one exception: its license lets us depend on it. Step 1 decides whether we depend on it or just learn from it.

Key facts:
- **Auth:** Teams first-party public client `1fec8e78-bce4-4aaf-ab1b-5451cc387264`, redirect `https://login.microsoftonline.com/common/oauth2/nativeclient`.
  - Auth code with `amr_values=mfa`, with device code as the fallback.
  - One refresh token is redeemed for each audience (FOCI): `api.spaces.skype.com`, `chatsvcagg.teams.microsoft.com`, `presence.teams.microsoft.com`, `ic3.teams.office.com`, Graph, and so on.
- **Skypetoken:** `POST teams.microsoft.com/api/authsvc/v1.0/authz` returns the skypetoken plus `regionGtms`. Every service host (chat, AMS, middle tier, calling) comes from `regionGtms`; never hardcode a region.
- **Chat:** `{chatService}/v1/users/ME/conversations[...]` covers listing, history, sending (`RichText/Html`), reactions (`properties?name=emotions`) and read state (`consumptionhorizon`).
  - Teams and channels come from CSA: `/api/csa/api/v1/teams/users/me`.
  - Profiles come from the middle tier: `/api/mt/{region}/beta/users/...`.
  - Images go through AMS: `as-prod.asyncgw.teams.microsoft.com`.
- **Real-time:** Trouter, a socket.io v0.9-style websocket.
  - Connect with `go.trouter.teams.microsoft.com/v4/a`, then register with `teams.microsoft.com/registrar/prod/V2/registrations`.
  - Ping every 30 s, acknowledge each push, and reconnect after every skypetoken renewal.
- **Presence:** `presence.teams.microsoft.com` with `pubsub/subscriptions`, `getpresence` and `forceavailability`.
- **Calls (phase 2):**
  - Signaling uses the NGC conversation service and call controller, with URLs from `regionGtms`.
  - Media is ICE plus SRTP: SDES for meetings, DTLS for 1:1 calls.
  - Audio is Opus. Video and screenshare are H.264 constrained baseline.
  - Teams adds its own SDP attributes (`x-ssrc-range`, `x-source`), RTCP app feedback, and SDPs compressed with a dictionary taken from Microsoft's client.

**Main risk:** Conditional Access in your tenant (AADSTS53003, device compliance, token protection) could block a non-Microsoft client. Step 1 tests this first, before any GUI work.

## Architecture (Cargo workspace)
```
msteams-rework/
  plan.md  progress.md  .gitignore (target/, captures/, *.har)
  crates/
    teams-core/   # no UI deps. auth, token store, http client, regionGtms,
                  # chatsvc, csa, mt, ams, trouter, presence. tokio + reqwest + tokio-tungstenite
    teams-store/  # SQLite cache (rusqlite): conversations, messages, users, sync cursors
    teams-media/  # (phase 2) ICE/SRTP/RTP, Opus, H.264 HW enc/dec, screen capture
  app/            # gpui desktop app (+ gpui-component for widgets), wry webview for login only
  tools/probe/    # tiny CLI to exercise teams-core end-to-end without the GUI
  captures/       # your HAR/pcap files — gitignored, never committed
```
Design principles:
- No telemetry at all. The only traffic is the APIs we call ourselves.
- Tokens are stored in the macOS Keychain using the `keyring` crate.
- The app identifies itself with Teams-like `x-ms-client-*` headers, with the values taken from the captures.

## Parity checklist (definition of done = you uninstall Teams)
This checklist lives in `plan.md` as checkboxes. A feature is ticked only once it has been checked against the official client.

- [ ] **Identity:** work account login exactly like Teams (MFA, SSO), multiple accounts, tenant switching, guest tenants, sign out.
- [ ] **Chat:**
  - [ ] 1:1 chats, group chats and meeting chats.
  - [ ] Rich text formatting, code blocks, quotes, emoji, GIFs and stickers.
  - [ ] @mentions, including @team and @channel.
  - [ ] Reactions, edit and delete, reply and forward, pin and save messages.
  - [ ] Read receipts, typing indicators.
  - [ ] "Copy link" on a message (right-click and the hover bar's "…"), in the exact URL shape Teams copies; with Teams' clipboard HTML, toast, and "Sender: preview" paste/send/display; built 2026-11-24, to tick once a copied link is opened in official Teams.
  - [ ] Last-read line, "New messages" jump button, slide-up animation for live messages (Boss, 2026-11-23); all animations opt-in via a Settings toggle, off by default.
  - [ ] Chat management: mute, hide, pin chats, rename group chats, add or remove people.
  - [ ] Adaptive Cards and bot messages.
  - [ ] Message translation, if your tenant enables it.
- [ ] **Teams and channels:**
  - [ ] Standard, private and shared channels.
  - [ ] Posts with threaded replies, announcements, channel @mentions.
  - [ ] Channel files tab (SharePoint), channel and team settings, join and leave teams.
- [ ] **Files:** upload and download, inline previews (images, PDFs, Office files open in the browser or Office), OneDrive and SharePoint browser, Loop component display.
- [ ] **Activity feed:** mentions, replies, reactions, missed calls, with filters.
- [ ] **Notifications:** native OS notifications, per-chat and per-channel settings, Do Not Disturb, quiet hours, dock and tray badges.
  - [x] Rework macOS notifications (Boss, 2026-11-19): styled like Teams, with the Parley app icon, the sender's avatar, chat or channel name, a message preview, and click-through to the message. Done 2026-11-25 (branch `0xSeb/notif`). Click-through to the message is not verified live; see progress.md.
- [ ] **Presence:** status, status message with expiry, automatic Away and Busy (In a call / In a meeting), out-of-office display.
- [ ] **People:** search, profile cards, org chart, contacts and favourites.
- [ ] **Search:** messages, people and files across chats and channels.
- [ ] **Calendar:** day, week and work-week views; create, edit and cancel meetings; RSVP; Teams meeting links; join from the calendar.
- [ ] **Meetings:**
  - [ ] Joining: from link, calendar or chat; pre-join screen with device check; lobby and admit.
  - [ ] Audio, video and screenshare (whole screen or one window, with computer sound).
  - [ ] Roster, mute others, raise hand, reactions, meeting chat.
  - [ ] Background blur and replace, PowerPoint Live viewing. (Blur and replace done 2026-11-24, portable, docs/calling.md §27; PowerPoint Live open.)
  - [ ] Recording and transcription controls and consent; viewing captions; breakout rooms.
  - [ ] Spotlight and pin, gallery and speaker layouts.
  - [ ] Present and give or take control.
  - [ ] In-call device controls (Boss, 2026-11-19), as in Teams' Mic and Camera dropdowns: switch speaker and microphone mid-call, speaker volume slider, live mic level meter, noise suppression toggle; switch camera mid-call and camera settings (brightness adjust, soft focus, mirror, background). Audio side done 2026-11-24 (branch 0xSeb/callaudio): speaker volume slider, live mic meter, mute/unmute sounds (Settings toggle), mid-call mic/speaker switching checked live; camera settings done 2026-11-24 (branch 0xSeb/callvideo, Camera menu and pre-join, docs/calling.md §27). Polish 2026-11-24 (branch 0xSeb/callpolish): the Mic button fills with our voice, the pre-join preview keeps 16:9, Stop sharing fits the bar, join and leave chimes (Settings › Call sounds).
  - [x] Meeting in its own window (Boss, 2026-11-19; done 2026-11-23, setting on by default): a call can run in a separate window, so you can Cmd-Tab between the call and your chats and keep reading messages during a meeting.
- [ ] **Calls:**
  - [ ] 1:1 and group VoIP calls.
  - [ ] Call history, voicemail.
  - [ ] Transfer and hold.
  - [ ] PSTN dial-out and dial-in, if your tenant has Teams Phone.
- [ ] **Devices:** choose microphone, speaker and camera; headset media keys; test call.
- [ ] **Apps and tabs:** Planner, Wiki and OneNote tabs, plus other third-party tabs, rendered in an embedded webview. They are web apps in the official client too, so this is exact parity.
- [ ] **Settings:** theme (light, dark, high contrast), language, start on login, privacy (read receipts toggle), keyboard shortcuts identical to Teams.

## Steps

### Phase 1: chat (macOS)
- [x] **M0 Bootstrap** (done 2026-10-30)
- `git init`, create the workspace skeleton, `.gitignore`, `plan.md`, `progress.md`.
- Check that gpui builds on this Mac (it needs the full Xcode toolchain and Metal).
- Verify: `cargo build` passes and a gpui "hello" window opens.

- [x] **M1 Auth spike (go/no-go)** (done 2026-10-30: GO)
- Use a wry webview window to open the `authorize` URL for client `1fec8e78`.
- Catch the navigation to `.../nativeclient?code=` and exchange the code for tokens.
- Store the refresh token in the Keychain. Mint tokens for each audience. Call authz to get the skypetoken and `regionGtms`.
- Add device-code login as the fallback.
- Verify: `probe whoami` prints your name, tenant, chat host and skypetoken expiry. Restarting the probe reuses the stored refresh token without logging in again.

- [x] **M2 Read chat** (done 2026-10-30, spot-checked by Boss)
- Conversation list with paging.
- Message history.
- Teams and channels from CSA.
- Batched profile lookups.
- SQLite cache with incremental sync.
- Verify: `probe chats` and `probe history <id>` match what the web client shows.

- [x] **M3 GUI shell** (done 2026-10-30, checked by Boss)
- A Teams-like layout:
  - left rail: Activity, Chat, Teams, Calendar
  - list pane: chats, or teams with their channels
  - conversation pane
- Message rendering covers a subset of Teams' HTML: bold, italics, links, code blocks, quotes, mentions, emoji, and inline AMS images fetched with the skypetoken.
- Avatars, timestamps and unread markers.
- Verify: you can browse all your chats and channels in the app, and it's compared side by side with Teams screenshots.

- [x] **M4 Real-time** (done 2026-10-30; phone→app live checked by Boss; sleep/Wi-Fi check deferred, see below)
- Trouter connect, registrar registration, push handling and acknowledgements.
- Reconnect with backoff, and re-register after skypetoken renewal.
- On `message_loss`, catch up over REST.
- Verify: messages sent from your phone appear in the app within about 1 s, and the app survives sleep and a network change.

- [ ] **M5 Compose** (implemented 2026-10-30; API verified live; UI checks deferred, see below)
- Send rich text, edit, delete, reactions, @mentions, typing indicators, mark as read, reply in channel threads, paste images (AMS upload).
- Verify: each action shows up correctly in the official client.

- [x] **M6 Presence and notifications** (done 2026-10-30, checked by Boss)
- Get and set presence, subscribe to presence changes.
- Native macOS notifications, unread counts, dock badge.
- Verify: your presence changes are visible to a colleague, and a new message raises a notification.

- [ ] **M7 Complete the non-call features**
- Activity feed.
- Search: messages, people and files.
- Files: OneDrive and SharePoint browsing, upload, previews.
- Calendar: views, create, edit and RSVP.
- People: profile cards, org chart.
- Chat management: pin, mute, hide, forward, save.
- Adaptive Cards rendering.
- Tabs in an embedded webview.
- Status message, out-of-office.
- Settings, keyboard shortcuts.
- Multi-account and guest tenants.
- A signed `.app` bundle.
- Verify:
  - Every chat, channel, file, calendar and people item on the parity checklist is ticked after a side-by-side check with the official client.
  - Benchmark: idle RAM and CPU against official Teams, recorded in `progress.md`.
  - **Milestone: you use the app daily for all non-call work.**

### Phase 2: meetings and screenshare (macOS)
- [ ] **M8 Call recon**
- Capture a meeting join and a screenshare from the web client: HAR, Trouter frames, and a `chrome://webrtc-internals` dump.
- Then capture the same with mitmproxy against the desktop app.
- Document the signaling sequence in `docs/calling.md`.
- **Static recon done (2026-11-03), captures pending.** `docs/calling.md` covers the following, all from the web calling stack (`calling-pluginless` chunk) and none seen on the wire yet:
  - Signaling: NGC over flightproxy `epconv`, with Trouter `callAgent/…` callbacks; join/create bodies; in-call links (leave, mute, admit, hold, raise hand); incoming eventId 107.
  - Media: MS-SDP dialect, standard TURN via TRAP, DTLS-SRTP, H.264 + Opus, screenshare as an extra `m=video`.
  - The `48:calllogs` format (verified live).
  - A Rust stack recommendation: str0m plus a TURN client crate.
- **Captures analysed (2026-11-04):** Boss's Meet now, test call and screenshare HARs confirm the HTTP side.
  - Skypetoken is accepted; the exact client header and capability values are known.
  - Meet now = MT `schedulingService/create`, then epconv (no SDP), then a join POST with the SDP to `conversationController`.
  - Test call = epconv with SDP, then `/add` the echo bot.
  - Camera and screenshare are reinviteless `updateMediaDescriptions` on fixed mids (1 and 11).
  - Our 13-m-line multi-stream offer is documented.
- **Capture d (netlog + rtcstats):**
  - The Trouter callbacks were decoded. Calling has its own Trouter socket; the SDP answer and the cc links come in `call/acceptance`, and the ack is the Trouter reply body.
  - The MP answer: no ICE-lite, relay candidates on UDP 3480 / tcp-pass 3478, `setup:passive`, its own PT numbers.
  - Still missing: the calling registrar values and the TRAP URL (one startup netlog, `docs/calling.md` §10), and the MCP data-channel schemas (needs our own media, M10).
- M8 is complete enough for M9; only the startup netlog is optional.

- [x] **M9 Signaling** (2026-11-04; the roster check moved to M10)
- Conversation and call-controller messages: join, roster, admit, mute and hang-up.
- Verify: our client shows up in a meeting's roster, with no media yet.
- Done: `teams-core::calling` + `probe call meetnow|echo`, on a separate calling Trouter socket registered as `SkypeSpacesWeb` (values from the startup netlog). Verified live, alone: Meet now create, epconv, join with our MS-SDP offer, `call/acceptance` (MP answer, acked in the Trouter reply), mute/unmute, keepalive, leave; the echo test call. The MP keeps a media-less call for at least 120 s.
- **Not met: the roster.** Without media the server never lists us (`getAllParticipants` empty, no `rosterUpdate`, no evt 115); in the web capture the roster arrives once ICE+DTLS connect. Coordinator decision: verify it in M10. Admit and hand/reactions are not wired yet (bodies known, `docs/calling.md` §5f/§6e). See `docs/calling.md` §12.

- [ ] **M10 Media transport** (step 1 done 2026-11-04: media up, in the roster)
- ICE, SDES and DTLS SRTP, RTP and RTCP, including Microsoft's extensions.
- Evaluate `str0m` (sans-IO WebRTC in Rust) and extend it, or build on the `webrtc-rs` components.
- Verify (carried over from M9): after ICE+DTLS connect, our endpoint appears in the Meet now roster (`rosterUpdate`, evt 115, `getAllParticipants`). TURN credentials come from `GET /trap/tokens` (`docs/calling.md` §7).
- **Step 1 done:** new crate `teams-media` (str0m 0.25, `aws-lc-rs`, Direct API, own thread). The M9 MS-SDP offer carries str0m's ICE credentials and DTLS fingerprint; the MP's answer is parsed by `msdp` and applied directly. Verified live (4 runs, alone): ICE in 40–70 ms from our LAN host candidate, DTLS 1.2 (the MP's certificate is ECDSA, so no `openssl`), our endpoint `in call` in `rosterUpdate`, evt 115, Opus silence out, and the echo bot's audio in (about 1.1–1.4 k RTP packets per 30–40 s). About 1.9 % of a core for the whole probe in release. `getAllParticipants` stays empty, so the roster comes from `rosterUpdate`. See `docs/calling.md` §13.
- **Left for M10:** TURN fallback (TRAP + UDP 3478 / TCP and TLS 443) and ICE-TCP for UDP-blocked networks; the data channel and MCP `syn` (not needed for the roster); declaring the video receive streams.

- [ ] **M11 Audio and video in** (step 1 done 2026-11-04: audio both ways, call screen)
- Audio: Opus through `cpal`, with echo cancellation.
- Video in: H.264 decoded with VideoToolbox and rendered as gpui video tiles.
- **Step 1 done:** `teams-media` audio pipeline (libopus static from Homebrew, jitter buffer with FEC/PLC, cpal devices at their own rate with a linear resampler). Verified live: our test tone goes through the echo bot and comes back at the level we sent; the echo call creates no chat; 6.4 % of a core for the whole probe. App: call screen (dark stage, timer, roster, Mute, Leave, talking ring), Settings → Devices (mic/speaker dropdowns, saved; Make a test call), Calendar Join in the app only for the dev meeting (`PARLEY_DEV_MEETING`); leave on Leave, window close, quit and SIGTERM/SIGINT. See `docs/calling.md` §14.
- **Left for M11:** echo cancellation (macOS Voice Processing IO, not done: use headphones), Boss's by-ear test (`progress.md`), video in.
- **Boss by-ear test passed (2026-11-04):** the features work, and sound quality is OK.
- **Later (Boss, 2026-11-04):**
  - background noise suppression;
  - switching devices during a call;
  - better audio quality;
  - echo cancellation.

- [ ] **M12 Screenshare out (the main goal)**
- Capture with ScreenCaptureKit: one window or display, downscaled on the GPU, at an adaptive 5–30 fps.
- Encode with VideoToolbox hardware H.264, only sending frames that changed.
- Verify: share a 4K or Retina screen for 60 s, measuring CPU, energy impact and RAM against official Teams sharing the same content. The numbers go in `progress.md`.
- **Status (2026-11-04):** pipeline, signaling, probe and UI done (docs/calling.md §15). **Verified live:** the MP receives our stream (RTCP RR, TWCC up to 4 Mbit/s, 5 PLIs per share, 0 loss) and the roster shows us sharing. Measured live on the 5K display: 8.6–9.3 % CPU, 23 MB (whole probe). Pending (Boss): seeing the picture from another client, the app's Share round trip by click, and the official-Teams numbers for the comparison (`progress.md` deferred checks). Known gap: str0m padding after a share.

- [ ] **M13 Full meeting and calling parity**
- Meeting features:
  - Pre-join screen, lobby and admit.
  - Roster actions, raise hand, reactions, meeting chat.
  - Layouts, spotlight and pin.
  - Captions, recording and transcription controls, breakout rooms, PowerPoint Live viewing.
  - Give or take control.
  - Call in a separate window, next to the main window (Cmd-Tab between them).
  - In-call Mic and Camera dropdowns: hot-switch speaker, mic and camera, speaker volume, mic level meter, noise suppression, camera settings.
  - Background blur and replace: done 2026-11-24, portable Rust with our own segmenter runtime (no Apple Vision/Core ML), docs/calling.md §27.
- Calls:
  - 1:1 and group calls, incoming call UI, call history, voicemail.
  - Hold and transfer, plus PSTN if your tenant has it.
- Devices: device selection, test call, headset keys.
- Notifications: macOS notifications reworked with the app icon, sender avatar, chat name, preview and click-through.
- Verify:
  - Every remaining parity checklist item is ticked.
  - **Milestone: official Teams is uninstalled from your Mac.**

### Phase 3: other platforms
For each platform, the verify step is the full parity checklist passing on that OS.

- [ ] **M14 Linux**
- 2026-11-24, milestone 1 done (branch `0xSeb/linux`): builds on Ubuntu 24.04, sign-in (wry on WebKitGTK), chat list, conversations and sending work; session in the Secret Service via `keyring`. Calls compile; camera and sharing show "not on this platform yet". Build steps in README › Linux.
- 2026-11-24, milestone 2 (branch `0xSeb/linuxcalls`): calls on Linux. Audio on PipeWire with WebRTC AEC3 echo cancellation (sonora), OpenH264 decode and encode, V4L2 camera (MJPEG/YUYV) through the effects, X11 screen sharing (XShm + Composite), received shares and cameras, tray icon, notifications as Parley, bundle script. Details and CPU in docs/calling.md §29.
- [ ] Screen capture on Wayland with the xdg portal ScreenCast and PipeWire.
- [x] Hardware encoding with VA-API, OpenH264 as the fallback (2026-11-25, branch `0xSeb/linuxhw`): sending the 720p30 camera 138 % → 63.5 % of a core; MJPEG through static TurboJPEG; libva loaded at run time. docs/calling.md §30.
- [ ] VA-API decode (kept OpenH264: a few % at best without a zero-copy surface) and VA-API JPEG decode (the largest cost left on the camera path).
- [x] Secret Service for token storage.
- [ ] Outline around the shared window; a stable camera id (by bus, not /dev node).

- [ ] **M15 Windows**
- Screen capture with Windows.Graphics.Capture.
- Hardware encoding with Media Foundation.
- Credential Manager for token storage.

### Later
- Choose a license and publish on GitHub.
- Set up CI builds for all three platforms.

## What I need from you
1. **HAR capture now:**
   - Open Chrome in incognito with DevTools open: Network tab, "Preserve log" ticked, "Disable cache" ticked.
   - Log in at teams.microsoft.com.
   - Open a 1:1 chat, a group chat and a channel. Send a message, react to one, paste an image, and change your presence.
   - Save the HAR file into `msteams-rework/captures/`. It contains your tokens; it stays local, is gitignored, and will never be committed or sent anywhere.
   - Chrome HAR files include websocket frames, so this also covers Trouter.
2. **Device management:** is your Mac managed by Intune or Company Portal, and does your company require a compliant device to use Teams? This decides whether the M1 login can work.
3. **Screenshots** of the official Teams views (chat list, a conversation, teams and channels, calendar) as the visual reference. These are needed for M3, not immediately.
4. Burp or mitmproxy is **not needed yet**. It comes in at M8.

## Deferred checks (Boss to run when convenient)
- [ ] **M4 resilience**: sleep the Mac for ~1 min then wake, and switch Wi-Fi networks. Expect "Offline, reconnecting…" briefly, then recovery, with messages sent in the meantime appearing.
- [ ] **M3 sign-in button**: `probe logout`, then the in-app "Sign in" flow (requires MFA).
- [ ] **M5 compose UI**: about 2 minutes in your notes-to-self chat. Launch with `PARLEY_DEBUG_OPEN=48:notes ./target/release/parley`, then:
  1. Type `hello **bold** _it_ \`code\``, then Enter: it is sent, formatted.
  2. Shift+Enter inserts a line break instead of sending.
  3. Hover a message, click 👍: a pill shows `👍 1`. Click the pill: the reaction is removed.
  4. Hover your message, click ✎, change the text, Enter: the message is updated and marked "Edited". Esc cancels editing.
  5. Hover, click 🗑: "This message has been deleted."
  6. Copy a screenshot (⌘⌃⇧4), paste it into the composer: a thumbnail appears. Enter sends it and the image shows inline.
  7. In a group chat, typing `@` and a few letters suggests names. Pick one but **don't send** unless you want to notify that person.
  8. In a channel, posts show replies indented with "↩ Reply". Replying would post publicly, so only check that the "Replying to …" banner appears, then press Esc.

- [x] **M6 notifications and badge** (Boss, 2026-10-30): run `scripts/bundle-macos.sh release && open target/release/Parley.app`.
  1. Allow notifications when macOS asks. (Launching with `PARLEY_DEBUG_NOTIFY=1` posts a test notification.)
  2. With the app in the background, a message from someone else raises a banner. Clicking it opens that chat.
  3. No banner appears for muted chats, while you're on Do not disturb, or for the chat you're currently looking at.
  4. The dock badge shows the number of unread, non-muted chats (8 at the time of writing) and drops as you read them.
- [x] **M6 status** (Boss, 2026-10-30): click your avatar at the top of the rail and pick Busy. A colleague, or Teams on your phone, sees Busy. Then pick Reset status. Leave the Mac untouched for 5 minutes: you go Away, and come back Available on input. (Not tested so far because it changes what colleagues see.)
- [ ] **M7 so far**: about 2 minutes.
  1. **Activity:** click an item and its chat or channel opens; the rail badge counts unread items.
  2. **Profile card:** click a sender's name or avatar. The card shows title, department and email; **Chat** opens your 1:1 with them.
  3. **Channel threads:** long threads show "Show N earlier replies".
  4. **Settings, Theme:** Light, Dark and System all switch correctly.
  5. **Calendar:** Day, Work week and Week; ‹ › and Today navigate; click an event, then **Open chat** opens the meeting chat, and **Join (browser)** opens Teams in your browser until our own meetings exist (M9+).
  6. **Right-click a message:** Reply (quote in chats, thread reply in channels) and Copy text. On your own messages, also Edit and Delete. Hovering now shows only the quick reactions.
  7. **Profile pictures:** in the chat list (1:1 chats), next to messages, in the Activity feed, on profile cards and in the rail. People without a photo keep their initials.
  8. **Group chats** show the merged member picture; teams and pinned channels show the team picture.
  9. **Unified Chat list:** sections (Favorites, your custom sections, Chats, Teams and channels). Click a header to collapse or expand it; collapse state syncs with Teams. Filter chips: Unread, Channels, Chats, Meeting chats. The Teams tab is gone.
  10. **Sections:** the folder+ button creates a section. Right-click a section header to rename or delete it. Right-click a chat or channel for "Move to <section>", "Move to Chats", Mute/Unmute, Mark as unread/read, and Copy link (paste the link into official Teams to check it).
  11. **Drag and drop:** drag a chat onto another chat in the same section to reorder; onto a different section's chat or header to move it; onto "Chats" to take it out of its section. Channels from "Teams and channels" can be dragged into sections.
  12. **Channel notifications:** right-click a channel and pick All new posts, Feed only, Mentions only (default) or Off; the status bar confirms.
  13. **List search box** (in the Chat pane): filters chats and channels by name as you type, and shows matching People after a short pause.
  15. **Activity:** the Unread / @Mentions / Tag mentions chips filter the feed; the search icon filters by text; "…" offers Mark all as read and Notification settings (opens Settings → Notifications).
  16. **Status messages** have Copy and ✕ buttons. Errors stay until closed; info messages fade.
  14. **Top search bar** (⌘E): typing shows message suggestions; Enter opens the results page with All, Messages, Files and People tabs. Clicking a message opens its chat, a file opens in the browser, a person opens your 1:1. Esc closes the page.
- [x] **Chat list "hidden" question**: Boss says keep hidden group chats hidden by default, with a "Show hidden chats" setting.: CSA marks all 50 of your 1:1 chats and 38 old group chats `hidden`. New Teams clearly ignores this for 1:1 chats, so the app now lists them all. Do you see those old group chats (last active before 21/10) in official Teams? If not, I'll filter hidden group chats out again.

## Verification approach
- Every milestone has a concrete check, listed above. It is run, and the result is logged in `progress.md`.
- `teams-core` gets unit tests built from anonymised fixtures taken from your HAR files: message parsing, HTML conversion, Trouter frame codec, token-expiry logic.
- Every API feature is exercised by `tools/probe` against your real account before it's wired into the GUI.
- Before/after resource benchmarks use `top`/`powermetrics` and Activity Monitor's Energy tab: idle chat in M7, screenshare in M12.
