# Progress log

Newest first. Every session ends with an entry here. Milestone checkboxes are in `plan.md`.

## Current status (snapshot, 2026-11-02 evening)

### Where we are
- **Phase 1, chat (macOS):**
  - M0–M4 and M6 are done.
  - **M5** (compose) is implemented, with its API verified live; the UI click-through is deferred.
  - **M7** (non-call features) is about two-thirds done.
- **Phase 2** (meetings and screenshare): M8 recon done (static 2026-11-03, Boss's captures 2026-11-04, startup netlog for the calling registration and TRAP). **M9 signaling works live** (2026-11-04: Meet now and the echo test call, alone, no media; we are not in the roster until media connects, which moved to M10). Only MCP is still unknown. Calls tab with call history done 2026-11-03. **Phase 3** (Linux and Windows) hasn't started.
- 100 tests pass (`cargo test --workspace`). The ponytail quality review's must/should findings are all fixed (`ponytail-review-2026-11-02.md` and `review-fixes-report-2026-11-02.md` sit next to the repo, in `/Users/seb/orca/workspaces/msteams-rework/`). The working tree is committed. The full history is in `git log` and the dated entries below.

### What works today, against Boss's real tenant
- **Sign-in and session:**
  - Login looks like Teams: a webview with MFA, using the Teams desktop client ID.
  - The session is stored in the Keychain (debug builds go through `/usr/bin/security`, so rebuilds don't prompt).
  - Tokens for every audience come from one refresh token (FOCI).
- **Chat list (new-Teams model):**
  - Sections (Favorites, custom sections, Chats, Teams and channels), each collapsible, with the collapse state synced to Teams.
  - Filter chips: Unread, Channels, Chats, Meeting chats.
  - Drag and drop to reorder within a section or move between sections. Create, rename and delete sections.
  - Right-click: Move to section, Mute, Mark unread, Copy link, channel notifications.
  - Hidden group chats can be shown via a setting.
  - Presence dots, profile, group-chat and team pictures, unread state, and a dock badge.
- **Conversations:**
  - Rich text (mentions, emoji, code, quotes, lists, tables), inline images and GIFs (authenticated AMS), file attachments as links, post subjects.
  - Reactions; edit, delete, reply and quote (edits keep mentions, emoji, images and quotes).
  - Channel threads drawn as Teams-style cards: post, divider, indented replies, "Show N earlier replies", Reply footer.
  - Typing indicator, history paging, and live updates over Trouter. New messages keep the scroll position.
  - Read receipts: ours are sent only while the window is in front; others' show as "Seen" / "Seen by N" / "Seen by everyone" (chats up to 20 members), refreshed every 20 s while the chat is open.
- **Compose:** Enter to send, Shift+Enter for a new line, markdown subset, @mentions, image paste and upload, edit/reply/quote modes. The right-click message menu has Reply, Copy text, Edit and Delete.
- **Search:**
  - The list search box filters people, chats and channels.
  - The top search bar (⌘E) shows suggestions (floating above everything) and opens a results page with All, Messages, Files and People tabs.
  - Clicking a message hit or an Activity item opens the conversation at that exact message (paging older history if needed), tinted briefly, with the search terms marked.
- **Activity:** feed with filters (Unread, @Mentions, Tag mentions), a text filter, Mark all as read, type badges, and opening the source chat or channel. Read state is stored on the server like Teams (per-item `isread` plus the mark-all bookmark), so it survives restarts.
- **Calendar:** Day, Work week and Week grids; event details; Open meeting chat; Join in the app (pre-join first) or in the browser.
- **Meeting chats:** a Join in the header: in the app for any meeting whose join link gives a `MeetingRef` (2026-11-06; the dev meeting is also listed on top of Chats), with a globe button to join in the browser; meetup-join links in messages open the pre-join screen.
- **Calls (history only):** Calls rail item with a missed-calls badge; History with All / Missed / Incoming / Outgoing, direction and duration, hover Chat. Placing calls comes with M9.
- **Presence and notifications:** status menu, auto-Away after 5 minutes idle, native macOS notifications (needs the `.app` bundle), notification settings.
- **Startup:** a pulsing splash until the first chat list is ready (with a timeout fallback).
- **Security and robustness:** auth tokens only go to real AMS hosts over https; message links open only http/https/mailto; token expiry survives sleep; a revoked sign-in shows the login screen; HTTP and websocket timeouts.
- **Zoom:** ⌘= / ⌘- / ⌘0 and View menu, 80–200 %, saved (2026-11-19).
- **Settings:** Show hidden chats, Desktop notifications, Mentions/1:1 only, Resource bar, Theme (System, Light, Dark).
- **Resources:** about 90–130 MB RAM (footprint, which the status bar shows since 2026-11-05) and about 2–3 % idle CPU (release), against about 1.6 GB and 50 %+ for official Teams on the same Mac. A proper benchmark is still to do (M7).

### How to run
- App: `cargo run -p parley --release`, or `scripts/bundle-macos.sh release && open target/release/Parley.app` (the bundle is needed for notifications).
- CLI probe: `cargo run -p probe -- <cmd>`. Commands: whoami, sync, chats, history, send, act, sendimg, search, listen, presence, manage, sections-selftest, nss-selftest, `call meetnow|echo [secs]` (live call, alone, max 120 s; `PROBE_CALL_DUMP=<dir>` keeps callback bodies), get <svc> <path>…
- Dev aids:
  - `PARLEY_DEBUG_OPEN=<n | conv id | tab:activity|teams|calendar|calls|settings | search:<q> | jump:<q> | activity:<n> | filter:<name>>`
  - `PARLEY_DEBUG_OPEN=call:dev` joins the dev meeting directly (no pre-join screen); `prejoin:dev` shows its pre-join screen; `prejoin:dev:join` turns the camera on and the mic off there, presses Join now after 8 s and leaves 60 s later.
  - `PARLEY_DEBUG_NOTIFY=1|<conversation id>`: the newest cached message from someone else as a real banner, 8 s after start (needs the bundle started with `open`)
  - `PARLEY_DEBUG_THEME=light|dark` (overrides the saved theme, for screenshots)
  - `PARLEY_DEBUG_SIGNED_OUT=1` (the welcome screen; the session isn't read)
  - `RUST_LOG=…`
  - Screenshots: `target/tmp/shot.sh` runs a private instance and closes only its own PID.
  - `PARLEY_DEBUG_CLICKS="wait:20;move:x,y;left:x,y;right:x,y;key:escape"`: real mouse and key input through gpui (`Window::dispatch_event`), for click tests without Accessibility access. Points are from the window's top-left (the content runs under the transparent title bar; checked 2026-11-23); steps are 1.5 s apart, counted from sign-in. `file:x,y,path[|path…]` drags files in from Finder and holds them; `release:x,y` drops them; `drop:x,y,path[|path…]` drags and drops in one step (reliable while Boss uses the Mac).
  - `PARLEY_DEBUG_TRAY="<secs>:<menu item title>|close|shot:<png>;…"`: presses menu bar icon items through the real menu (for when a menu bar manager such as Thaw hides the icon), closes the window, or saves the icon as PNG; each step logs the menu.
  - `PARLEY_DEBUG_SHARE_ONLY=<title>`: the share picker lists only that source (e.g. `Parley share test` from `tools/share-test-window.swift`), for scripted share clicks.
- Requirements:
  - Rust 1.99.1 (pinned in `rust-toolchain.toml`) and Xcode's Metal toolchain.
  - Santa: `AllowedPathRegex` for this repo's `target/` (edited profile `~/Downloads/santa_standalone.msteams-rework.mobileconfig`).

### Open questions for Boss
- Resolved 2026-11-02: hide/delete chat (`unpinnedTime` + `historyHiddenTime`) is dropped; Boss doesn't remember what it was. Not implemented.
- Resolved 2026-11-02: **Mark all as read** in Activity also clears the badge in official Teams (confirmed by Boss).
- Resolved 2026-11-02: the Grafana screenshots were sent by mistake; ignore them.

### Pending click-through checks
These are listed in `plan.md` under "Deferred checks":
- M4 sleep/Wi-Fi resilience
- M3 in-app sign-in
- M5 compose UI (8 steps)
- "M7 so far" (16 items: Activity, profile cards, threads, theme, calendar, right-click menus, pictures, sections, drag and drop, notifications, both search boxes, status messages)
- From 2026-11-02 (Boss checked jump-to-message from search; these are still to do):
  - Scroll position stays put when a message arrives in a busy chat.
  - A chat stays unread while the window is in the background.
  - "Seen" appears within ~20 s after someone reads (needs colleagues online).
  - Inside channel cards: hover toolbar, right-click menu, Reply, Show earlier replies.

### Known gaps and next steps
1. **Rest of M7:**
   - Files: OneDrive and channel Files browsing/upload via Graph.
   - Org chart on profile cards (Graph manager / directReports).
   - Adaptive Cards rendering (bot and connector messages currently show a "Card message" notice).
   - Starting a new chat (needs a capture).
   - Search tabs for Channels and Group chats (result shapes unknown).
   - Multiple accounts and guest tenants.
   - Signed `.app`, and an idle benchmark against official Teams.
2. **Polish:**
   - Edit still drops bold, list and code formatting (mentions, emoji, images and quotes are kept).
   - Deleting the newest message doesn't update the chat preview until the next resync.
   - **In progress (Boss, 2026-11-02, reference screenshots in `target/tmp/specs/shots/teams-ref-1..4.png`):**
     1. ~~Full-size image viewer~~ (done 2026-11-02, see log).
     2. ~~Image hover actions~~ (done 2026-11-02). **Deferred by Boss (2026-11-03):** Share/forward and Favorite stay greyed out until captured.
     3. ~~Message hover bar like Teams~~ (done 2026-11-02).
     4. ~~Emoji picker popover~~ (done 2026-11-02).
     5. ~~Emoji picker in the compose box~~ (done 2026-11-02).
   - ~~GIF and sticker pickers~~ (done 2026-11-19); formatting toolbar.
   - Pausing gpui's display link while idle.
3. **Phase 2** (M8–M13): meeting recon captures, NGC signaling, media transport (ICE/SRTP), audio/video in, **screenshare out with ScreenCaptureKit + VideoToolbox (the original goal)**, then full meeting/calling parity.
4. **Phase 3:** Linux (M14), then Windows (M15).

### Code map
- `crates/teams-core`: protocol client, no UI.
  - Auth: `auth`, `authz`, `session`, `secret`; `migrate` (one-time move from the msteams-rework Keychain item and folders, 2026-11-05).
  - Chat data: `chat`, `csa`, `mt`, `ams`, `richtext`, `activity`, `calls`.
  - Other services: `calendar`, `presence`, `notifications` (NSS), `search` (Substrate), `teams` (channel files and members via Graph, join/leave), `trouter`.
  - Calls: `calling` (M9 signaling: Meet now, join, test call, mute, leave, MS-SDP offer, calling Trouter callbacks).
- `crates/teams-media`: call media (M10): str0m ICE + DTLS-SRTP on its own thread (`Media`), the MP's MS-SDP answer parser (`msdp`); M11 audio: `opus`, `jitter`, `audio` (cpal devices, pipeline, RNNoise), `vpio` (macOS Voice Processing IO for echo cancellation).
- `crates/teams-store`: SQLite cache (sidebar, messages, profiles, cursors, kv) and sync.
- `crates/teams-login`: webview sign-in.
- `app/`: the gpui desktop app (package and binary `parley`, bundle `Parley.app`, id `rs.parley.app`).
  - Window: `shell` (main window), `chat_list` (list builder), `conversation`, `composer`, `calendar`, `calls`, `prejoin` (pre-join screen), `call` (in-call screen), `forward` (Forward this message dialog), `saved` (Saved page).
  - Search, settings and look: `search`, `settings`, `theme`, `avatar`, `links`.
  - Teams pages: `team_pages` (channel Files tab, channel/team info, Join a team).
  - Infrastructure: `backend` (tokio bridge, caches), `platform` (dock badge, idle time), `tray` (menu bar icon), `stats`.
- `tools/probe`: CLI for protocol work.
- `docs/protocol.md`: every endpoint we use, as observed and verified.
- `captures/`: HAR files (gitignored, never committed).

---

## 2026-11-25: Linux hardware video (branch 0xSeb/linuxhw)
**Goal:** cut "sending a 720p30 camera" on the X270 (138 % of a core) well below 50 %, use the GPU for screen sharing too, OpenH264 as the clean fallback. Then (Boss): Parley must start and work on any Linux machine.

**Done (details, licences, numbers in docs/calling.md §30):**
- **Profile first** (debug log per stage): OpenH264 ~73 % of a core, MJPEG decode ~26 %, conversions ~10 %, self view ~5 %.
- **VA-API encode** with cros-codecs (BSD-3): Constrained Baseline with its SPS rewritten (constraint flags, colour description, no timing so live fps changes don't break decoders), a real IDR on PLI/FIR, live bitrate/fps, `EncSlice` or `EncSliceLP` by capability.
- **Fallback to OpenH264**, logged once: `PARLEY_VIDEO_SW=1`, no libva, no device or encoder, a failed child-process test (i965's full encoder aborts on this Kaby Lake), an error at start or mid-stream.
- **libva at run time**: hidden trampolines filled by dlopen, so `ldd` is the same as main's and Parley starts without libva (checked live with libva hidden: OpenH264, 0 lost).
- **TurboJPEG** for MJPEG (static `libturbojpeg.a`, 2.x API), zune-jpeg for the rest; NV12 straight to the GPU path.
- Screen share: encoder made on the capture thread; outgrown XShm segments detached (audit item).

**Numbers** (release, % of one core / private RAM, X270 otherwise idle):

| State | main | VA-API | `PARLEY_VIDEO_SW=1` |
|---|---|---|---|
| Sending a 720p30 camera | 138–143 % / 100 MB | 63.5 % / 107 MB | 135.9 % / 96 MB |
| Sending the camera with blur | — | 132 % / 125 MB | 183 % / 114 MB |
| share-bench, 1080p screen, moving | — | 60 % / 45 MB | 91.5 % / 68 MB |
| Viewing a 720p camera | 38 % / 107 MB | 33.8 % / 116 MB (decode unchanged) | — |

**Verified live** (dev meeting, each run < 2 min, left): camera 1280×720 30 fps on the Mac via VA-API and via OpenH264, 0 lost, picture right; PLI answered by an IDR; 1080p share via VA-API decoded on the Mac, 0 lost; libva hidden: started and sent via OpenH264.

**Tests:** `cargo test --workspace` passes on macOS and Linux, no new warnings (clippy clean on the new code). New: VA-API encode → OpenH264 decode (Constrained Baseline flags, level, IDR on request, live rate changes; skipped without VA-API), TurboJPEG vs zune-jpeg, NV12 vs I420 scaling.

**Not done:** the target "well under 50 %" (63.5 %: MJPEG decode ~19 %, media 11 %, UI 11 %, self view 6 %; VA-API JPEG decode is the next lever), VA-API decode, AMD/NVIDIA hardware (no machine), a VA surface pool.

---

## 2026-11-25: code-audit fixes, the 5 small real bugs (branch 0xSeb/audit)
- The full code-audit scan found 0 critical or high findings, and these 5 are fixed. **Save to Downloads** (images and channel files) now goes through one `save_numbered` helper that claims the name with `create_new`, so two saves can't overwrite each other (new test `saves_never_overwrite`). **HEIC drop** converts through a random temp name claimed with `create_new`, and the temp file is cleaned up even when `sips` can't start. **VideoToolbox decode callback** no longer unwraps a lock. **macOS speaker callback** skips a null buffer. **Linux XShm** detaches the server side when our own attach fails. `cargo build` and `cargo test --workspace` pass on the Mac; `screen_linux.rs` isn't compiled here (no Linux target).
- **Not done:** the 31 complexity refactors and the glib upgrade (other branches are editing those files, and glib needs upstream releases). Also found: `Shm`'s Drop never calls `shm_detach`, so the server keeps every outgrown segment until the share ends.

---

## 2026-11-25: Teams-style notifications (branch 0xSeb/notif)

**What:** banners now use Teams' own wording, copied from the Teams banners in this Mac's Notification Center records:
- **1:1 chat:** the sender, then the text.
- **Group chat or meeting:** the chat's name, then "First name: text".
- **From the Activity feed** (new: before this, only chat messages raised banners):
  - "👍 Ann reacted to your message", with "Chat with …" or "Team > Channel" as the subtitle and the message as the body.
  - In channels: "Ann @mentioned you", "Ann replied in a thread", "Ann posted a new message", with "Team > Channel" as the subtitle.
  - Missed calls: the caller and "Missed call". A click opens Calls.
  - Chat mentions aren't repeated, because the chat message already raised one.
- **Banner text** (`notify::message_text`): mentions show as names, emoji are kept, HTML is stripped, cards show their text, files show "📎 name". A message that is only a picture, GIF or sticker shows "Sent an image", "Sent a GIF" or "Sent a sticker".
- **Chat list previews:** they no longer put a space after inline tags ("Hi Ann, …", not "Hi Ann , …").
- **Sender's picture:** the cached avatar is attached. Without one, an initials PNG in the app's avatar colours is rendered with resvg and cached in `~/Library/Caches/Parley/notify`. Teams itself attaches no picture.
- **macOS:** posts through `UNUserNotificationCenter` itself (`app/src/notify.rs`), because gpui's notification has only a title and a body. It sets the subtitle, `threadIdentifier` = the conversation, the default sound and the avatar attachment. The identifier is still the conversation, so gpui's delegate reports the click, opening a chat still dismisses its banner, and a new message replaces the old banner after removing it, so it alerts again.
- **Click:** brings the window back (also when it was closed to the menu bar), opens the chat or channel and scrolls to and highlights the message (`Shell::notified` remembers it per conversation).
- **Rules:** no banner for our own messages, muted chats, the chat open in the active window, Do not disturb, notifications off, or anything older than 2 minutes or already read in the feed. "Mentions and 1:1 only" also lets reactions and channel replies through only when they are mentions. Missed calls always pass.
- **Linux:** posts through `notify-rust` (the same version and zbus setup as gpui). The avatar goes in the image-path hint. A newer banner from the same conversation replaces the older one (`replaces_id`). The default action comes back on a channel, and `Shell` opens the message.
- **Dev aid:** `PARLEY_DEBUG_NOTIFY=1` (or `=<conversation id>`) posts the newest cached message from someone else as a real banner, 8 s after start so it isn't queued behind banners other apps show at launch.

**Verified:**
- `cargo test -p parley`: 107 pass. New tests: `banner_text_like_teams` (mentions, emoji, HTML entities, image, GIF, sticker, file, card), `lines_like_teams` (title and body shapes from real Teams records), `initials_like_the_app`.
- Linux (X270): `cargo check -p parley --tests` and the notify tests build and pass in `~/parley-notif`.
- Live on the Mac with a debug bundle started with `open -n` (Townhall chat):
  - The banner reads "Townhall" / "Christoph: There ain't no step challenge…" with the sender's photo on the right. Screenshot: `target/tmp/notif/banner-group-chat.png`.
  - The delivered record in usernoted's database has the title, subtitle, body, `threadIdentifier` and a JPEG attachment.
  - Parley is authorized with alert style Banner.

**Not verified:**
- **Click-through to the message, live.** Two other Parley instances (other worktrees) were running with the same bundle id, and macOS sent the click to one of them. My instance never logged `notification clicked`.
- Reactions, replies, mentions and missed calls as real pushes: nobody was messaging, and colleagues weren't asked.
- A Teams banner next to ours: no Teams banner could be triggered. The comparison uses Teams' stored records instead.
- **Debug bundle icon:** the app icon square was blank on the debug bundle. LaunchServices has no icon for that path; the release bundle in /Applications should show it.
- Banners from a binary started directly (not through `open`) were recorded but never shown on screen. One `open` run also didn't show its banner.
- **Linux at runtime:** banners, the avatar hint and clicking a banner weren't run on Linux; only compile and unit tests.

---

## 2026-11-24: Parley on Linux, milestone 2: calls and polish (branch 0xSeb/linuxcalls)
**Goal:** calls on Linux at parity with macOS, then polish (Boss: "full parity on calls, then polish").

**Done (details, licences and CPU in docs/calling.md §29):**
- **Audio:**
  - cpal's native PipeWire host. Its PulseAudio host under-consumed the speaker (~30k of 48k samples/s), and its ALSA host listed raw PCMs.
  - 10 ms buffers (the default was ~2 s of delay).
  - Echo cancellation is WebRTC AEC3 in pure Rust (`sonora`), ~38 dB ERLE.
- **Video in:** OpenH264 decode to BGRA, drawn as gpui images with the tile's fit, the replaced ones dropped from the atlas.
- **Camera out:**
  - V4L2, choosing MJPEG 720p30 on the X270 (raw YUYV only does 360p30), then the existing effects, the self view, and OpenH264 encode on its own thread.
  - The Mac probe decoded the real camera at 1280×720, 30 fps, 0 lost.
- **Screen sharing (X11):**
  - Picker with thumbnails. Captures with MIT-SHM, and a window through its Composite pixmap (raised by the security review: a covering window can't leak).
  - The share policy is the macOS one.
  - Live: the display at 1920×1080 and a window at 806×562 from the app's picker (banner, Stop sharing), both decoded on the Mac.
- **Received shares** fit the stage in the pop-out call window.
- **Polish:**
  - Tray icon: a StatusNotifierItem via `ksni` on async-io. On tokio it switched zbus to tokio and the keyring's blocking calls panicked.
  - Notifications and the dock show Parley and its icon (app id `rs.parley.app`, `.desktop` file).
  - The window title reads Parley instead of an empty strip.
  - Ubuntu fonts.
  - Status-bar RAM = RssAnon + RssShmem (VmRSS counted the mapped binary).
  - `scripts/bundle-linux.sh`: stripped 76 MB, tarball 29 MB, `install.sh` into `~/.local` (run on the laptop with the coordinator's OK).

**Numbers** (release, % of one core / private RAM):

| State | CPU / RAM |
|---|---|
| Idle | 1 % / 59 MB |
| Viewing a 720p camera | 38 % / 107 MB |
| Viewing a 1080p moving share and a camera | 32 % / 139 MB |
| Sending a 720p30 camera | 138 % / 100 MB |
| Sharing a window | 14 % / 87 MB |

**Tests:** `cargo test --workspace` passes on macOS and Linux. New: AEC3 echo removal, device filtering, 720p encode→decode round trip, YUYV/JPEG/BGRX conversions, AVCC, mode choice, tray icons, Linux RAM.

**Not done:**
- Wayland screen sharing (portal + PipeWire).
- VA-API (done 2026-11-25, above).
- The mic itself: the laptop's mic records digital silence system-wide, asked; the path was checked through the speaker monitor.
- The shared-window outline.
- Stable camera ids.
- One `.SystemUIFont` warning at startup, before gpui-component names Ubuntu.

## 2026-11-24: Parley on Linux, milestone 1 (branch 0xSeb/linux)
**Goal:** chat on Ubuntu: it builds, signs in, the chat list loads, and messages read and send. Calls only need to compile.

**Tested on** Boss's ThinkPad X270 (Ubuntu 24.04.5, X11, Intel HD 520 on Mesa Vulkan, 4 cores, 7 GB RAM).

**What it took:**
- **gpui `x11` + `wayland` features** (`gpui-platform`, Linux only). Without them gpui on Linux silently runs headless: the app starts and idles, and no window ever shows.
- **Login webview:** wry's raw-handle `build` is X11-only on Linux, so it uses `build_gtk` on tao's GTK vbox (WebKitGTK). The rest of the flow (separate `--login` process, PKCE, navigation handler) is unchanged.
- **Token storage:** no change needed. `keyring` 4 already uses the Secret Service on Linux (GNOME Keyring here), and the session survives a restart.
- **libopus:** `.cargo/config.toml` points `OPUS_LIB_DIR` at Homebrew, so Linux exports `OPUS_LIB_DIR=/usr/lib/x86_64-linux-gnu` (`libopus-dev`). An environment variable overrides cargo's `[env]`.
- The rest of the macOS-only code (AppKit, VideoToolbox, ScreenCaptureKit, AVFoundation, CoreAudio VPIO, tray, dock badge) was already behind `cfg(target_os = "macos")` with stubs. The 11 dead-code warnings that only show on Linux are gated the same way.
- Apt packages are in README › Linux.

**Verified live (screenshots in `target/tmp/linux/`):**
- Sign-in window (`01-login.png`); Boss signed in on the laptop.
- Chat list with sections, avatars and presence (`02-chat-list.png`).
- Self-chat history (`03-conversation.png`).
- One message sent to the self-chat, "Parley on Linux: send test (Ubuntu 24.04, X11)" (`04-sent.png`).
- Desktop notifications show up.
- Restart keeps the session.
- Release build, signed in, idle (`05-release-idle.png`).

**Numbers (release, signed in, chat list, idle 120 s):** 1.0 % of one core, RSS 198 MB (66 MB anonymous). Debug idles at 6.7 % and 186 MB. A release build on the laptop takes 20 min at `-j3`.

**Tests:** `cargo test --workspace` passes on Linux (101 + 142 + 72 + 10) and on macOS (105 + 142 + 73 + 10). There are no warnings on Linux, and none new on macOS.

**Not working or not checked on Linux:**
- Calls: camera and screen sharing show "not on this platform yet"; call audio (cpal on ALSA) is untested. No calls were made.
- No tray icon or unread badge.
- The notification's app name shows as "Unknown".
- An empty client-side title bar sits above the toolbar row (gpui CSD).
- Font warnings: `.SystemUIFont` and "DejaVu Sans Mono" fall back.
- The first launch drew dark and later launches light; the cause was not checked.
- Wayland was not tried.
- Release builds keep the session under the `parley` keyring service and debug under `parley-dev`, as on macOS. For the release measurement the dev session was copied across (python `gi.Secret`).

## 2026-11-24: Join takes one click; the first pre-join opens at once (joinspeed 2)
**Why:** Boss, testing 1a1e04f: later joins are fast, but the first join after launch is slow, and the header Join needs 1–4 clicks before the pre-join screen opens.

**Lost clicks (cause):** the join guard (`call::join_activation`) took a mouse click only while gpui reported the pointer over the button. While a button is held, gpui's hover listener reports **every mouse move as "not hovered"** (`has_mouse_down` in `Interactivity`), so a 1 px move between press and release, which is common on a trackpad or mouse, cleared `join_hovered`, and the release was refused (`Join ignored`). **Fix:** the guard reads the hover state **at mouse down** (`join_armed`, meeting chat and calendar Join). A real press comes after the pointer moved onto the button. gpui's accessibility press is a down/up with no move first, so it is still refused. Test `join_click_with_a_jitter_is_taken` (press, 1 px move, release: gpui says not hovered, and the click is taken); `join_click_survives_a_rerender` still refuses the accessibility-style press.

**Cold first join (cause):** the pre-join screen lists cameras (AVFoundation) and audio devices (CoreAudio) on the UI thread when it opens. A process's first listing loads the device plug-ins and took **1020 ms** for cameras (cold launch, Boss's devices: C920, Wave Link virtual devices, JDS DAC, Teams Audio). The window froze right after the Join click, which also looks like a lost click. The call path itself was not cold: the cold-launch join was in the call at 1.64 s (1.24–1.70 s warm, next entry). **Fix:** `prejoin::warm_up_devices` lists them once on a background thread at launch (613–675 ms, off the UI), so the first pre-join only reads warm lists.

**Before / after** (debug, private instance, dev meeting only, ms):

| | before (cold launch) | after (cold launch, 2 runs) |
|---|---|---|
| pre-join open on the UI thread: cameras listed | 1020 | 0 / 0 |
| … audio devices listed | 1035 | 14 / 12 |
| … mic meter open (screen shown) | **1134** | **106 / 93** |
| Join now → in the call | 1637 | 1369 |
| Join now → first roster | 1864 | 1621 |

Live click check: `PARLEY_DEBUG_CLICKS="wait:12;move:1170,78;drag:1170,78,1171,78"` (press, 1 px move, release) on the dev meeting chat's Join logged `join requested by meeting chat Join, mouse click`, and pre-join opened 93 ms later. The old code refuses that exact sequence (unit test). Logs are in `target/tmp/joinspeed/cold*.log` and `click1.log`.

**Not verified:**
- A first join with real audio devices, since the runs use silence. The probe's cold open of Boss's devices was 1.5 s; since the earlier fix it overlaps the 1.1–1.4 s of signalling.
- The release build.
- The calendar Join (same change, the dev meeting isn't a calendar event).
- Pre-join Cancel unregistering: the click run was killed with pre-join open, so its calling registration expires on its TTL.
- Whether gpui's accessibility press, which moves gpui's pointer to the centre, could arm a second press after a frame. That gap is unchanged from before.

## 2026-11-24: call polish: speaking mic, pre-join preview, Stop sharing, join and leave sounds (branch 0xSeb/callpolish)
- **Speaking mic** (Boss: the toolbar Mic button, not the tile label): unmuted, the Mic button's glyph fills from the bottom in the speaking blue with our voice, in 4 steps (`bar::mic_step`: -40 dBFS lights the first, -10 dBFS fills it), on top of the tile's blue speaking border. `bar::MicLevel` is a view of its own: it reads `Controls::mic_level` at 20 Hz and redraws only when the step changes (nothing while quiet or muted; muted shows mic-off as before).
- **Pre-join preview:** it was a fixed 270 pt high box in a column stretched to the window's height, so flex shrank it into a strip in a normal window (the picture cropped). Now the column keeps its content height (`items_start`, the page scrolls) and the preview is 16:9 (`prejoin::preview_size`): the column's width, smaller in a short window so the camera and mic toggles stay in view, never under 192 × 108.
- **Stop sharing:** the toolbar button kept the 58 pt button width, so "Stop sharing" wrapped onto two lines and overflowed the bar. It is now as tall as its neighbours and as wide as its label on one line (red, icon over label).
- **Join and leave sounds:** our own synthesized chime (`audio::call_chime`): three soft bell-like notes of a C major triad, 90 ms apart, rising when we get connected, falling when a call we were in ends (our Leave or the call ending); about 0.5 s, peaking near the mute cue's level. `audio::play_cue` plays it on its own cpal stream (portable) on the selected speaker at the speaker volume, so the leave chime outlives the call's devices. The Settings toggle "Play sound when muting" is now **Call sounds** (same `mute_sound` setting) and covers both. Automated runs (`PARLEY_DEBUG_CALL_AUDIO`) play no chime.
- **Verified live** (dev meeting only, 7 runs of about 70 s, each left by itself; shots in `target/tmp/callpolish/`): join and leave chimes logged on the JDS Labs speaker at volume 100 (`cue: 23040 samples`; heard only by whoever sat at the Mac); toolbar Mic filling with the test tone (`mic-toolbar-*`); Stop sharing while sharing the synthetic test window, dark and light (`stop-sharing-*`); pre-join at 900×600 dark and 1600×1100 light with the synthetic camera (`prejoin-*`). The call stage and bar are dark in both themes.
- **Not verified live:** the Mic fill following a real voice (only the steady test tone; the step mapping is unit-tested), the pre-join with the real camera, a window shorter than 600 pt (unit-tested). Screenshots of covered windows go stale (macOS stops drawing them): a 1900×1150 window kept enough of it visible.

## 2026-11-24: faster meeting join (joinspeed)
- **Measured** (debug build, private instance, dev meeting only, `PARLEY_DEBUG_OPEN=prejoin:dev:join`: camera on, mic off, Join now after 8 s, left after 60 s; `PARLEY_DEBUG_CALL_AUDIO=silence`). New timing log, off unless asked for: `RUST_LOG=join=info` logs ms since Join now for each step (calling Trouter, offer, epconv, conversationController join, `call/acceptance`, media start, audio devices ready, ICE, DTLS, first RTP, post-join endpoint state, camera, every rosterUpdate) and how long the call screen took to open. Logs are in `target/tmp/joinspeed/`.
- **Where the time went before**, ms after Join now:

  | step | run 1 | run 2 | run 3 |
  |---|---|---|---|
  | calling Trouter connected and registered | 433 | 510 | 321 |
  | epconv answered | 786 | 1019 | 1231 |
  | conversationController join answered | 1074 | 1249 | 1387 |
  | `call/acceptance` (MP answer) | 1748 | 1594 | 1742 |
  | ICE + DTLS connected, **call screen in the call** | **2000** | **1958** | **2028** |
  | first rosterUpdate (people on the stage) | 4054 | 3771 | 4088 |

- **Causes:**
  1. The audio devices were opened on the media thread before ICE started. The silence runs above don't show this. Opening the devices without a call (`probe audio-bench`) took 0.5–1.5 s with your devices (Wave Link Teams mic, JDS DAC, noise suppression), 1.1 s for the defaults and **3.5–3.8 s with echo cancellation (Voice Processing IO)**. All of that came on top of the 2 s.
  2. Opening the camera (about 0.8 s, AVFoundation) ran inside the call loop, so the first rosterUpdate waited behind it every time.
  3. The calling Trouter connected only after the click (0.3–0.9 s).
- **Fixes (no protocol change, same requests in the same order):**
  1. `teams_media::audio::Opening` opens the devices on their own thread from Join on, beside the signalling. The media thread starts ICE and DTLS at once and takes the pipeline when it is ready (silence until then, nothing while muted). Device and processing changes made before then go through the shared `Controls`.
  2. `Running::camera_start` opens the camera on a blocking thread, and its result is its own branch of the call loop. Turning the camera off while it opens waits for the open, then stops it.
  3. `Backend::prepare_call` connects the calling Trouter when the pre-join screen opens. Join takes it, and Cancel unregisters it. The call uses the newest connection if it reconnected meanwhile (`connected_surl`, unit-tested).
- **After** (same setup, 3 runs):

  | step | run 1 | run 2 | run 3 |
  |---|---|---|---|
  | calling Trouter (prepared on the pre-join screen) | 1 | 1 | 1 |
  | epconv answered | 428 | 643 | 283 |
  | conversationController join answered | 736 | 864 | 583 |
  | `call/acceptance` (MP answer) | 1132 | 1382 | 1088 |
  | ICE + DTLS connected, **call screen in the call** | **1393** | **1699** | **1241** |
  | first rosterUpdate | 1655 | 1875 | 1460 |
  | camera on (server told) | 2687 | 2754 | 2345 |

  In the call: **2.0 s → 1.2–1.7 s**. People on the stage: **3.8–4.1 s → 1.5–1.9 s**. With real devices the saving is bigger, because the 0.5–3.8 s device open now overlaps the 1.1–1.4 s of signalling instead of adding to it. What is left is server time (epconv, join, MP answer: about 1.1–1.4 s) plus ICE and DTLS (0.15–0.3 s).
- **Not verified:**
  - A join with real audio devices. The live runs used silence, as the brief requires, and the device times come from `probe audio-bench` without a call.
  - Your 10 s, which I never reproduced: the before runs took 2 s with silence. The gap is probably device open plus camera plus a release/debug difference, but no join was measured on your instance.
  - Join with the call window popped out: one run, 240 ms to open the window (debug), 2.4 s in the call.
  - Pre-join Cancel unregistering the prepared Trouter (code path only, not run live).
- Launches: 9 private instances in all. Presence answered "Endpoint limit exceeded" on the 7th, and the join still worked.

## 2026-11-24: in-call audio: speaker volume, live mic meter, mute sounds, device switching checked
- **Mic menu** (`app/src/call/bar.rs`): a speaker volume slider under the Speaker list (0–100 %, live while dragging, saved on release as `Settings::speaker_volume`) and the pre-join screen's 12-bar level meter under the Microphone list (`prejoin::meter`, now shared; 20 Hz while the menu is open, also while muted, so you can check the mic before unmuting). The menu scrolls when it is taller than the window (the Echo cancellation switch was cut off before on a 840 pt window).
- **Audio side** (`teams-media/src/audio.rs`, portable cpal path, no platform API): `Controls` gained `volume` (gain = (v/100)², applied to what we play before resampling), `mic_level` (newest 20 ms RMS) and `mute_cue`. The app now creates the call's `Controls` and keeps them in `CallHandle::audio` (`Media::start` takes them), so the UI reads the level and sets the volume without a command round trip.
- **Mute/unmute sound** (Boss, added 2026-11-24): our own synthesized cue, two soft 70 ms notes at about -26 dBFS, falling (660 → 440 Hz) on mute, rising on unmute. The pipeline queues it when the mute state changes (toolbar, shortcut and the main window's call bar all go through `Controls::muted`), not on joining muted, and mixes it only into playout, after the encoder's side, so it never reaches the call. Settings → Devices: "Play sound when muting" (on by default).
- **Verified live** (debug build, private instance, dev meeting, call in the main window via `PARLEY_DEBUG_CALL_WINDOW=off`, scripted with `PARLEY_DEBUG_CLICKS`, 7 runs of 30–75 s, each left the call): mic switched System default → RØDE NT-USB+ → Elgato Wave Link Chat Mix → System default and speaker → MacBook Pro Speakers → JDS Labs Atom DAC → System default, each reopened at once (`audio: devices …` log, no device errors) and `audio_out` kept rising at 50 packets/s throughout; the RØDE and the default mic gave a non-zero `mic_peak` after the switch. The choices were saved (settings row read back). Mute and unmute cues logged `6720 samples to the speaker (open)` on the JDS DAC; `mic_peak` stayed 0 while muted. Volume slider changes were saved (38 %, 51 %). Meter: the test tone (muted, nothing sent) lights 7 of 12 bars. Screenshots: `target/tmp/callaudio/menu-dark-30.png`, `menu-light-30.png` (full menu with meter), `final-dark-21.png`, `final-light-18.png`.
- **Found while checking:** the MacBook Pro Microphone gave only zeros after the switch: the lid is closed (clamshell), so macOS feeds silence; not a Parley bug. Elgato Wave Link Chat Mix also read 0 (a virtual mix with nothing routed). No device-switch bug found.
- **Not verified:** that the volume changes what you hear (nobody else talked in the dev meeting, so no received audio; the scaling has unit tests); the cue by ear; a scripted drag of the thumb upwards (synthetic drag events did not move it a second time; clicks on the track and the first drag worked); the call window (pop-out) path, which uses the same `CallView`. Boss's saved mic/speaker/volume were restored after the runs. Two runs sent 2–5 s of the -20 dBFS test tone into the dev meeting before the scripted mute; one run sent about 40 s of the real mic (device switching needs it).
- Tests: volume gain, cue shape (falling/rising, level, fades), cue only on a change and never encoded, mic level while muted. `cargo test --workspace` and `cargo build -p parley` pass with no new warnings.

## 2026-11-24: camera effects: mirror, brightness, soft focus, background blur and pictures (Camera menu, pre-join)
- **What:** Teams' Camera menu settings. *Mirror my video* (self view only, on by default), *Adjust brightness*, *Soft focus* (+ strength slider), *Background*: None / Blur / three bundled pictures / *Choose a picture…*. Saved in Settings (`camera_effects`), applied live in the call's Camera menu and on the pre-join screen. Others see the effects (they are applied before the encoder); the mirror stays ours.
- **How:** `teams_media::effects`, portable Rust on the captured NV12 planes, run on the capture queue; zero cost when off (no copy). Person mask from MediaPipe's selfie segmenter (Apache-2.0, 250 KB) run by our own ~250-line runtime `teams_media::segment` (5.2 ms per mask). tract was tried first and added 14 MB to the binary; ours adds 1.6 MB in all. Details, choice and numbers: docs/calling.md §27.
- **Measured** (release, dev meeting, synthetic 720p30 camera, probe viewer): CPU off 12.9 % (main 12.6 %), brightness 15.0 %, soft focus 24.2 %, blur 37.8 %, picture 35.7 %; footprint 97 → 116–120 MB with a background.
- **Verified live** (dev meeting, runs < 2 min, probe `--watch`): what the probe received for each effect (`target/tmp/callvideo/shots/`); brightness on the real (dark) camera lifts the picture's mean luma from 3.8 to 21.6.
- **Not verified:** segmentation quality on a real person (night, empty room), screenshots of the menu and self view (screen locked), the picture open panel by click. Linux/Windows: portable, but no capture there yet.
- `PARLEY_DEBUG_CAMERA_FX=brightness,soft:60,blur|image:dusk|image:<path>,nomirror` (not saved).

## 2026-11-24: message links look like Teams' ("Sender: preview…")

Boss's reference (official Teams, 2026-11-24): Copy link shows a "Copied to clipboard" toast and puts the URL as text plus `<meta charset='utf-8'><div itemprop="teams-copy-link"><a href="URL">Sender: text</a></div>` as HTML on the pasteboard; pasting shows the "Sender: text" link in the composer, and the sent message is `<p><a href="URL" rel="noreferrer noopener" title="URL" target="_blank">Sender: text</a></p>` with nothing else in `properties` (Boss's 11:28 self-chat message, read from the cache).
- **Copy link** now writes both (NSPasteboard, `platform::copy_rich`) and shows the toast (copy icon, top right of the messages).
- **Paste:** a Teams message link (ours or Teams') goes into the composer as its "Sender: text", taken from the pasted HTML's anchor, else from the cached message; it's kept with the draft like a mention, and the send turns it into Teams' anchor. Only links pasted into the draft get the label on send (security review: a typed URL must not carry a preview of a cached, maybe private, message the sender never saw); an unresolvable one stays a plain URL.
- **Label rule** (`links::message_label`, matched against 40-odd real Teams anchors in the cache): "Sender: text" cut at 82 characters plus "...", the post's subject instead of its text when it has one, "<Sender> message" for a card, then " | Channel" for a channel link. Older Teams variants (" | Team > Channel | Microsoft Teams", uncut texts) aren't reproduced.
- **Composer token** (Boss, after testing 1a1e04f): a pasted link is now one atomic inline token (gpui-component `InlineToken`) holding the URL and showing "Sender: text" in the message link colour, underlined; Backspace/Delete removes it whole and you can't type inside it. Editing a sent message brings its message links back as tokens (`EditParts.links`) and the edit re-sends Teams' anchor; a failed send that restores the draft keeps them. Not verified on screen (a Keychain prompt held the test build at sign-in; Boss checks the merged build). A link pasted while editing a message is still sent as a plain URL.
- **Received:** bare message-link anchors (e.g. Parley's earlier sends) show the same label when the message is cached; Teams' own already carry it. Clicks still open the message in-app.
- Verified: unit tests (clipboard HTML byte-for-byte as Teams', anchor parsing, labels, the HTML rewrite); a dry run copied in-app (pasteboard read back: Teams' HTML and URL) and pasted (dry-run HTML = Teams'); live in the dev meeting chat (1 message): the Teams clipboard pasted and sent, the stored HTML identical to Teams' 11:28 sample; a bare cached URL pasted gives the same HTML (dry run); the screenshot shows both the old plain-URL message and the new one as "Sebastien Marchal: Parley Copy link test (msglink worker)". Not captured: the toast and the composer text on screen (the test window opened behind a full-screen app and wasn't redrawn). Not done: editing a message keeps the label as plain text (the link is lost on edit); the composer shows the label as plain text, not link-styled.

## 2026-11-24: "Copy link" on a message

- The message menu (right-click, and "…" on the hover bar) has **Copy link** after Forward, in chats and channels; it puts the link on the clipboard and shows "Link copied". Arrow keys and Enter reach it like the other items.
- The link is the shape official Teams copies (checked against the links in Boss's cache), built by `links::message` (unit-tested):
  - Chat: `https://teams.microsoft.com/l/message/19:…@thread.v2/1795515589485?context=%7B%22contextType%22%3A%22chat%22%7D`
  - Channel: `https://teams.microsoft.com/l/message/19:…@thread.tacv2/{id}?tenantId=…&groupId=…&parentMessageId={post id}&teamName=CI%2FCD%20Infrastructure&channelName=ADNOC%20Private%20Cloud&createdTime={id}` (`parentMessageId` is the post, the message itself for a post; names encoded like `encodeURIComponent`).
- Pasting: the composer takes it as plain text and sends it autolinked (`<a href=URL>URL</a>`), which Parley opens in-app at the message (existing `links::target`). Official Teams sends the same URL but writes "Sender: message preview…" as the anchor text (seen in the cache: `properties.links` and `cards` stay empty, so the "pretty" text is only the anchor text the sending client chose). Parley doesn't build that text yet; it would need the linked message's sender and text at paste time.
- Verified live in the dev meeting chat (2 messages: a test message, then its copied link pasted and sent): menu copy, ⌘V into the composer, the sent HTML, and opening the link jumps to and highlights the message. Channel links: format checked by unit test against real Teams links and the menu checked dry in a channel; not copied from a channel in-app. Not checked: the link opening in official Teams.

## 2026-11-23: two Metal drawables per window; the viewer takes Esc after a click and blocks clicks
- **Drawables (own commit, easy to revert):** gpui sets `maximumDrawableCount` to 3 and doesn't expose it, so `platform::double_buffer` sets 2 on the window's `CAMetalLayer` via objc after the main and call windows open. `PARLEY_DEBUG_DRAWABLES=3` restores gpui's three for A/B checks, and `PARLEY_DEBUG_WINDOW=<w>x<h>` opens the main window at a given size.
- **Measured:** optimized build with debug assertions (`CARGO_TARGET_DIR=target/memfix-opt CARGO_PROFILE_DEV_OPT_LEVEL=3`; reads the keychain without a prompt). Window 2560×1410 pt on the 144 Hz 5K display. The long group chat was open, Animations on, with 30 scroll steps. A temporary probe redrew the chat every frame and logged frame intervals per 600 frames; it is not committed.

| | 3 drawables | 2 drawables |
|---|---|---|
| Footprint | ~320 MB | ~237 MB |
| IOSurface | 169 MB (3 × 56 MB drawables + small) | 113 MB (2 × 56 MB) |
| Frames over 10.5 ms (1.5 refreshes), median per 600 | ~5 (0.8 %) | ~12 (2 %) |
| p99 frame interval | ~10 ms | ~13 ms |

  Both p50s are 6.94 ms, the full 144 Hz. Two drawables roughly double the late frames under constant redraw; this wasn't judged by eye. No meeting video run: joining the dev meeting changes account state.
- **Viewer opened by clicking an inline image:** the image's text view took focus back for its selection when the click ended, so Esc and ‹ › keys didn't reach the viewer. The viewer now takes focus again after the click (`defer_in`). Real for mouse clicks: it is the same gpui input path that scripted clicks use.
- **Clicks went through the viewer:** a click on the open viewer reached the message under it and could open another image. The viewer now `occlude`s.
- **Checked:** with scripted clicks, image 1 → Esc → image 2 → Esc, twice over, all open and close.

## 2026-11-23: memory fix 3: the viewer keeps three images, a smaller inline budget, the second inline image opens again
- **Second inline image wouldn't open** (Jan's 17:14 message, Grafana screenshot): the HTML view gives every paragraph of one view the same element id (no source spans). `flow_chunks` already split paragraphs with code or text beside an image, but not image-only ones, so both clickable screenshots shared one view and click state, and only the first opened. Not new: 3aeaf7d already did it. Now `is_flow` also counts a clickable image (`href="image:`), so each gets its own view. Test: `each_clickable_image_gets_its_own_view`; checked with scripted clicks (both now open). The "cropped" look is the image itself: 1122×900 drawn at exactly 374×300 pt.
- **Viewer ring:** the viewer has its own image store, outside the budget. Each frame it keeps only:
  - the current image and its ‹ › neighbours (decoded ahead, at window × scale × zoom);
  - the strip's 256 px thumbnails.
  Everything else it decoded is dropped together with its GPU texture (`keep_viewer` → `App::drop_image`). Closing the viewer frees all of it, and so does leaving the chat (`on_release`). An image still downloading when it's dropped is discarded on arrival. Viewer decodes run one at a time, since each briefly holds the full-size original.
- **Inline images:** decoded at 800 px (2 × `IMAGE_BOX`, sharp on Retina), budget 48 MB (was 160 MB). Images drawn in the last second are never evicted, so a full screen can't thrash; the budget overshoots instead. Tests: `on_screen_images_are_not_evicted`, `viewer_ring_keeps_only_what_it_is_told`.
- **IOSurface (Boss: 169 MB):** `vmmap` on PID 95190 shows three 5120×2820 `CAMetalLayer Display Drawable` surfaces at 56.3 MB each. That is gpui's triple buffering (`set_maximum_drawable_count(3)` in gpui-apple), so it follows the window size. Two drawables would save 56 MB at a near-full-screen 5K size but risks dropped frames; not changed (design call).
- **Dev aid:** `PARLEY_DEBUG_VIEWER=<seconds>` opens the viewer on the newest attachment image that long after the chat shows (a baseline first).
- **Measured:** debug builds (a release copy can stall on a Keychain prompt). Channel 66dc… (11 attachment images), viewer opened at 40 s, Left ×25 (10 distinct images), Esc; `footprint` every 3 s:

| | 63e9be4 | After |
|---|---|---|
| Baseline before opening | 137 MB (Malloc Small 62, Large 2, GPU 10, IOSurface 33) | 132 MB (64, 2, 8.5, 33) |
| Peak (first decode) | 299 MB (Large 110, Small 81, GPU 45) | 262 MB (Large 107, Small 77, GPU 18) |
| While stepping | 234-241 MB | 170-180 MB |
| ~30 s after closing | 231 MB (Small 76, Large 48, GPU 45, IOSurface 33) | 149 MB (Small 62, Large 11, GPU 10, IOSurface 33) |

- **Left:**
  - **Opening peak:** about 130 MB above baseline for a moment, from decoding a full-size original before downscaling it.
  - **IOSurface:** the drawables are as above.
  - **Release build:** not re-measured.
  - **Esc after a link click:** in scripted runs Esc didn't close a viewer opened from an inline-image click (it does when the viewer is opened otherwise). Not looked into.

## 2026-11-23: memory fix 2: image viewer and image cache free what they no longer show
- **Cause (Boss, 3aeaf7d build):** stepping through images in the viewer reached 623 MB (IOAccelerator 221 MB, Malloc Large 217 MB). The viewer decoded every original at full size, and gpui's asset cache plus its GPU atlas kept each one for the life of the app; our LRU only held the encoded bytes.
- **Fix:**
  - **Our own decoding:** `ImageCache` decodes message and viewer images itself (`backend::decode`: EXIF orientation applied, BGRA like gpui) and hands gpui an `ImageSource::Render`, so gpui never caches them.
  - **Decoded-size budget:** the cache budget now counts decoded pixels, 160 MB.
  - **Eviction frees the GPU too:** evicted images are queued and dropped from the GPU atlas on the UI thread (`take_released` → `App::drop_image`, in the image-ready loop in `shell.rs`).
  - **Viewer:** decodes at most window × scale factor × zoom, rounded up to 512 px (`viewer_px`). Moving to another image or closing the viewer forgets every decoded size of the old one and drops its textures (`show_in_viewer`).
  - **Attachment thumbnails and the viewer strip:** 800 px (2 × `IMAGE_BOX`), one shared decode.
  - **Save and Copy:** still fetch the original.
  - **Tests:** `decode_caps_size_and_keeps_gif_animation`, plus eviction and forget checks in `image_cache_retries_failures_and_drops_least_used`.
- **Dev aid:** `PARLEY_DEBUG_VIEWER=1` opens the viewer on the conversation's newest attachment image (scripted clicks don't open inline-image links). `RUST_LOG=parley::conversation=debug` logs each image the viewer shows.
- **Measured:** debug builds, because a renamed release binary stalls on a Keychain prompt. Private instance on the channel with the most attachment images loaded (66dc…, 11 images; no chat had 20 loaded, and none could be added read-only). Viewer opened on the newest image, Left 25× (10 distinct steps), Esc; `footprint` every 3 s for 150 s:

| | Before (3aeaf7d) | After |
|---|---|---|
| Peak | 392 MB | 306 MB |
| After closing the viewer | 330 MB | 228 MB |
| IOAccelerator (GPU) at end | 105 MB | 45 MB |
| Malloc Large at end | 94 MB | 39 MB (within the cache budget) |

- **Left:** before, memory grew with every distinct image viewed; now it stays within the 160 MB decoded budget plus as much GPU memory, and drops when the viewer moves on. Avatars and composer thumbnails still go through gpui's cache (small: 96 px and 256 px). Not re-measured as a release build or with 20+ images.

## 2026-11-23: memory fix: images are drawn downscaled (286 MB steady, 732 MB peak before)
- **Cause:** gpui decodes every image it draws at full resolution and keeps it in its asset cache (and the GPU atlas) for the life of the app; our `ImageCache` LRU drops only the encoded bytes. A 12 MP photo or a Retina screenshot costs ~45-50 MB of RAM plus as much of GPU memory, even shown in a 670 pt bubble or as a 64 pt composer thumbnail. Boss's run (PID 19513, `heap -s`): 5 live blocks of exactly 42,106,880 bytes (a ~4096×2570 screenshot decoded as RGBA), 202 MB of the 286 MB footprint. The upload path was checked too: a 40 MB file adds 40-50 MB only while it uploads, then it is freed.
- **Not one commit:** inline images have been decoded full size since 2026-11-02. The 90-130 MB measured on 2026-11-05 had no big images on screen. composer2 and attach (2026-11-23) added drag and drop and the paperclip, which made big photos and screenshots common in the composer and in sent messages, so no bisect was run.
- **Fix:** `ImageCache::resolve` (message images, attachment thumbnails, GIF picker) now downscales anything over `SHOWN_MAX_PX` = 1600 px before gpui sees it, and animated GIFs are left as they are. The image viewer uses the new `resolve_full`, so it keeps full resolution for zoom. Composer thumbnails go through the new `backend::thumbnail` (256 px), and the original bytes are still what gets uploaded. Unit test `thumbnails_are_small_and_keep_small_or_broken_images`.
- **Measured** (release, private instance, `PARLEY_DEBUG_SEND_DRY=1`, `footprint` every 3-5 s; files in `target/tmp/memfix/`):

| Scenario | Before (cd841f6) peak / end | After peak / end |
|---|---|---|
| Idle, no chat open, 3 min | n/a (parser bug) / 93 MB | not re-run |
| Chat with the most images (124 small), 2.5 min | 164 / 131 MB | not re-run (no image over 1600 px) |
| Notes (with a Retina screenshot) + drop 40 MB file + drop 12 MP photo, 2 min | 279 / 232 MB (Malloc Large 47 MB, IOAccelerator 60 MB) | 185 / 157 MB (no Malloc Large, IOAccelerator 10 MB) |
| Boss's session (attach + browsing) | 732 / 286 MB (5 × 42 MB Malloc Large) | not reproducible privately; expected ~120 MB (5 × ≤6.4 MB) |

- **Left:** gpui's asset cache still never evicts, so each distinct image viewed stays decoded (now ≤10 MB each). The image viewer still decodes at full size. A real fix needs `remove_asset`/`drop_image` when our LRU evicts, which is a design change. The peak during a whole-file upload (file size × ~2 for a moment) is unchanged.

## 2026-11-23: one-click Attach button and real file attachments

- **Paperclip** in the composer's field, before emoji (same ghost `toolbar_button` size and hover). One click opens the macOS open panel directly (`prompt_for_paths`, several files allowed); tooltip "Attach files (⌥⌘O)"; ⌥⌘O does the same while focus is in the composer (`composer::AttachFiles`, key context `Composer`). Parley has one composer for posts, chats and thread replies, so replies get it too.
- **Picked and dropped files take the same path** (`Composer::drop_files`): images attach inline as before (AMS); any other file becomes a real attachment. "Only images can be attached for now" is gone.
- **Uploads like Teams** (`teams::upload`, `share_with`, `file_entry`; `Backend::upload_file`): chats go to our OneDrive's "Microsoft Teams Chat Files" (Graph simple PUT up to 4 MB, an upload session above), shared with the chat's members through a "specific people" edit link; channels go to the channel's SharePoint folder (`files_folder`). `conflictBehavior=rename` gives "name 1.txt" like Teams. The message carries `properties.files` in Teams' shape (docs/protocol.md, "Sending file attachments"). Edits now keep a message's files.
- **Chips** (gpui-component's `Attachment` card): icon, name, size and a remove x. Upload starts at once with a spinner and "Uploading…"; failures show in plain words ("Your OneDrive is full", "You don't have permission to upload here", "Couldn't read this file"…) with a red border. Send waits for uploads in progress (the Send button spins, the message goes when they finish); a failed chip blocks Send with a note until it's removed. Pure parts unit-tested: `file_chips_upload_then_send` (Uploading → Done/Failed, `ready`), `file_entry_like_teams`, and the edit test.
- Dev aids: `PARLEY_DEBUG_SEND_DRY` now also fakes uploads (4 s, nothing sent). `PARLEY_DEBUG_CLICKS` gains `drop:x,y,paths`: it drops 0.2 s after the drag enters, because gpui checks the drop target against the last painted frame, and in `file:`/`release:`'s 1.5 s gap a real pointer move over the window can take the hover away, which made scripted drops flaky. Probe: `sendfile <conv> <path>` and `delfile <drive> <item>`.
- **Verified live (private debug instances, `48:notes` only, tiny files; screenshots in `target/tmp/shots-attach/`):**
  - The probe sent a .txt. Its stored `properties.files` entry has exactly the keys of a file a colleague sent from Teams, and Parley renders it as a file.
  - Tooltip, two chips and a failed chip (missing file) in light: `1-tooltip-and-chips-light.png`.
  - The paperclip opens the open panel in one click: `2-open-panel.png`. ⌥⌘O opens it too (the panel window appeared after the key).
  - Chips uploading: `3-chips-uploading-light.png`.
  - Send pressed during uploads went out 2 s later, when they finished (dry run, logged).
  - A real UI send of a .pdf and a .txt dropped together: one message with both files, rendered in Parley (`4-sent-files-light.png`, `5-sent-files-dark-tooltip.png`).
  - Re-sending a name already taken gave "parley-attach-test 1.txt".
  - Cleanup: the 3 test messages were deleted (`deletetime` set). The 4 uploaded files, matched by name to their item ids, were deleted through Graph, and a GET on each now returns 404.
- **Not verified:**
  - Rendering in official Teams (not opened; only the key-by-key comparison).
  - Upload sessions over 4 MB (test files stay tiny).
  - Sharing with real chat members as recipients (only `48:notes`, which has none).
  - Channel uploads (unit-tested only, by rule).
  - Upload progress: a spinner only, no percent.
  - Removing a chip doesn't delete an already uploaded file from OneDrive.
  - The presence endpoint answered 403 "Endpoint limit exceeded" after about 15 private launches in a row; it is presence only, and those endpoints expire.

## 2026-11-23: composer: Up edits my last message; drag and drop files into the chat

- **Up to edit (Teams behaviour):** Up in an empty composer (no text, no attached images, not already editing) opens the existing edit flow (the menu's Edit) on our newest editable message: ours, not deleted, `RichText/Html` or `Text` (system and call events skipped). Chats: any of ours. Channels: the newest top-level post, or, while replying in a thread, our newest reply in that thread. The message is scrolled into view (`reveal`). Enter saves, Shift+Enter breaks the line, Esc cancels. Up while editing moves the cursor as usual (no stepping back, as agreed). The textarea binds Up to its own `MoveUp`, which gpui runs before key listeners, so the composer takes it with `capture_action`. The pick is `composer::last_editable` (unit-tested).
- Edit mode now puts the cursor at the end, like Teams; it was at the start (also for the menu's Edit). Esc pops one level: it leaves edit mode and keeps a thread reply in progress; a second Esc drops the reply or quote.
- **Drag and drop:** files dragged from Finder over the conversation pane (header, messages and composer; Parley has no separate thread pane, a thread reply goes through the same composer) show an overlay: accent border, faint accent tint, a "Drop to attach" pill. Images (png, jpg/jpeg, gif, webp, heic) attach like a paste, through the shared `Composer::attach_image`, and nothing is sent. HEIC goes through macOS `sips` to JPEG first (nothing in the app decodes it). Other files show "Only images can be attached for now": the composer has no file upload (OneDrive/SharePoint) yet. Files are read off the main thread. The type pick is `dropped_image` (unit-tested).
- Dev aid: `PARLEY_DEBUG_CLICKS` gains `file:x,y,path[|path…]` and `release:x,y`, real `FileDropEvent`s through gpui (the same path as a Finder drag). Its points are window coordinates; the old "28 pt under the title bar" note was wrong.
- **Verified live (private debug instances, 48:notes only, screenshots in `target/tmp/shots-composer2/`):** sent "composer2 Up test 2" with the probe; click, Up opened edit mode on it, skipping the two deleted messages below it (`1-up-edit-mode.png`); Up, Backspace ×2, Enter saved "composer2 Up test", confirmed by `probe history` (edited) and the "Edited" label (`2-edit-saved.png`); Up, Esc, Up, Esc left the composer empty, with focus kept (`3-esc-then-up.png`). A synthetic drag shows the overlay (`4-drop-overlay.png`); dropping png + jpg + heic + txt gave three thumbnails and the note, nothing sent (`5-dropped.png`). Test messages deleted afterwards.
- **Not verified:** a real Finder drag (only the synthetic `FileDropEvent`s above); Up in a channel or thread live (posting there isn't allowed; covered by the unit test); sending a dropped image (it is the paste path from there on).

## 2026-11-23: meetings in their own window (pop-out by default)

- **Settings › Devices › Open meetings in a separate window** (`Settings::call_window`, on by default, also for settings saved before it existed; used from the next call). Off keeps the in-window call screen as before. `PARLEY_DEBUG_CALL_WINDOW=on|off` overrides it for private instances.
- **Call window** (`app/src/call_window.rs`): the same `CallView` entity (stage, toolbar, panels, menus, in-call chat) re-hosted under the dark title strip (`shell::title_strip`, shared with the in-window screen), same unified titlebar and traffic lights as the main window. The title is the meeting name. It's 1100×720 and centred, and its last frame is saved (`Settings::call_window_bounds`). The in-call chat follows this window's activation.
- **Closing it leaves the call** (red button or ⌘W; no confirm, like Teams desktop). Leave from the toolbar or the bar closes the window. ⌘W now goes through `performClose:` (`platform::perform_close`, deferred one run-loop pass so gpui can run the should-close hook) instead of `remove_window`, for every window.
- **Main window during a pop-out call:** the call bar shows "name · timer" with Show call (it brings the call window front), Mute/Unmute and Leave. "Back to chats" in the call's More menu brings the main window front. Closing the main window only hides it (`orderOut`); the call goes on, and the Dock, the tray or Window ▸ Show Call Window bring the windows back. ⌘Q still leaves first (the quit hook now registers once).
- **Pre-join stays in the main window:** it is already there, shares the shell's settings flow, and the call window opens at Join now. That is the smallest consistent option.
- **Main window lookup:** `main_window()` was "any window but Settings", which could be the call window. It's now the handle saved when the main window opens (`settings_window::Handles::main`), if still open (`still_open`, unit-tested). Dock, tray, About and `PARLEY_DEBUG_CLICKS` use it.
- **Screen sharing:** display shares already exclude all of our app's windows (`screen::filter`), the call window included. No change was needed.
- **Verified live** (private debug instance, dev meeting only, `PARLEY_DEBUG_CALL_AUDIO=silence`, each run under 60 s). Shots are in `target/tmp/shots-popout/`:
  - Pop-out in dark and light: the call window plus the main window with the bar.
  - Clicking the bar (`PARLEY_DEBUG_CLICKS`) logged `call window to the front`, and the call window ended up front-most in the window list.
  - `PARLEY_DEBUG_OPEN=call:dev:close` closes the call window through `performClose`. It logged `call window closed, leaving` and then `call: left`.
  - ⌘Q during a pop-out call logged `call: left` before exit.
  - Off mode (light): the call is in the main window as before, and ⌘Q leaves.
- **Not verified:**
  - The call window becoming key after the click. The private instance wasn't the front app (Boss was working), so key status couldn't change. Only z-order was checked.
  - Closing the main window during a call (hide), the Window menu entry and screen sharing from the pop-out weren't clicked through.
  - The saved frame being reused on the next call wasn't checked live.
  - No settings-row screenshot.

## 2026-11-23: fixes1123: own-send pill, notes to self in Chats, dev meeting sort, animated "Seen", Settings first open, quiet sync retries

- **No "New messages" pill for our own sends** (`conversation.rs`): `set_messages` counts as at the bottom within `AT_BOTTOM_SLACK` (32 pt) of the end (`at_bottom`, unit-tested). Before, `is_scrolled_to_end` was exact, so rows that grew after layout (slide-in, the receipt moving, images) left it a few pt short. New messages from us always follow to the bottom and drop the anchor. Sending also clears the anchor: with a "Last read" anchor still set, the reload used to reveal the line again and raise the pill. Verified live in 48:notes: two messages pushed from the probe while at the bottom slid in with no pill (`shots-fixes1123/pill/`). The test messages were deleted.
- **Notes to self in Chats** (`shell.rs` `set_data`, `csa.rs`): `48:notes` comes in CSA's `privateFeeds` (now parsed, see protocol.md), never in `chats`. It is listed as "<my name> (You)" with my picture and presence (partner = my mri), always read, sorted by its last message and openable. A Favorites pin uses the same row. CSA returned it twice, so only the first entry is used. Verified live (`shots-fixes1123/list6/`).
- **Dev meeting no longer pinned on top:** the synthetic dev-meeting row was pushed above the sorted chats with no time. Now it and notes are extra `Chat`s that go through the one shared sort (`sort_by_recency`, which parses the time; a missing or unparsable time goes last; unit-tested). The dev meeting's time comes from its newest cached message, because its server `lastMessage` is empty (calls only). Until the thread has been opened once it sorts last.
- **Animated "Seen"** (`render_receipt`): when the receipt shows under a different message than last time (`receipt_moved`, unit-tested), it slides down 12 pt and fades in, with the same `appear` curve and 220 ms as the message slide-in. It's gated by Settings › Animations and macOS Reduce Motion (either off: it jumps). The first receipt drawn when a chat opens doesn't animate. Log line: `seen: under <id> (moved: true)`. Not captured live (it needs a colleague reading).
- **Settings opens immediately:** timing logs showed the device lists were built synchronously on the UI thread before the window could draw: audio 0.13–0.33 s, camera discovery (AVCaptureDeviceDiscoverySession) 1.15–2.0 s, so 1.3 s here. On Boss's machine with a cold CoreAudio or Continuity camera it's ~10 s, which fits. They're now listed on a background task, and the Devices section says "Loading…" until they arrive. Window open went from 1.32 s to 31–34 ms here, with lists filling about 2 s later. Devices are only listed, never opened.
- **Quiet sync retries** (Boss saw "Sync failed: http: error sending request…"): `teams_core::Error::is_transient` covers connect, timeout and request errors plus 5xx/429 (unit-tested), and `backend::SyncError` carries that flag. A transient sidebar sync failure shows "Offline, reconnecting…" (not an error toast) and retries after 2, 5, 15 and 30 s, then every 60 s (`sync_retry_delay`, unit-tested). A success, or a resync that succeeds, ends the chain. Other failures say "Couldn't refresh your chats: …". The conversation refresh no longer shows a red error line for transient failures, and clears it on success. Activity, calls history and presence already only logged. The calendar shows errors only on user navigation (left as is). Retry not exercised live (needs a network drop).
- Items 7 (Up edits last message) and 8 (drag and drop) moved to the composer2 worker. My finished item-7 patch is in `target/tmp/shots-fixes1123/item7-up-edit.patch`.

## 2026-11-23: "Last read" line, New messages / jump-to-latest button, slide-in for live messages, Animations setting

- **Last read line** (`conversation.rs`): when a chat opens, our horizon (`Backend::my_horizon`: `properties.consumptionhorizon` of `GET …/users/ME/conversations/{conv}`, now in protocol.md) and the first sync are awaited. The line then goes above the first newer message that isn't ours (`last_read_line`), drawn like the date divider in the accent, with that message's header forced on. The chat opens anchored at the line (`reveal` plus `anchor`, so the next refresh doesn't snap to the end). The read receipt now waits for this, so it can't move the line. The line stays while the chat is open and goes on reopen or when we send.
- **Jump button:** scrolled up when a message arrives → an accent "New messages" pill at the bottom-right, on the trailing keyline. Scrolled more than a screen up → a plain arrow. A click eases down to the end (a fraction of the distance per frame), or jumps straight there with Animations off.
- **Slide-in:** messages appended live at the bottom (after the opening sync) rise 12 pt and fade in over 220 ms, ease-out (`appear`). Frames are requested only while one is running. With macOS Reduce Motion they only fade. History is never animated.
- **Settings › Appearance › Animations** (Boss: "make all animations an opt-in settings also"): off by default, saved, and applied live through the `settings::Animations` global. It gates the slide-in, the smooth scroll and the floating call reactions, which show in place when it's off or under Reduce Motion. It doesn't touch the jump/search highlight tint or the splash's loading pulse, which are functional. `PARLEY_DEBUG_ANIMATIONS=on|off` overrides it for screenshots.
- **Verified live** with a private debug instance (`PARLEY_DEBUG_SEND_DRY`): the line on the Infra Alerts - Dev channel (light and dark), the pill after a message pushed to 48:notes while jumped up (light and dark), the arrow, and the Settings row. Shots are in `target/tmp/shots-lastread/`. The channel's horizon was unchanged afterwards, so the dry flag still skips receipts. The 48:notes test messages were deleted.
- **Not verified:** no mid-animation frame was captured. gpui doesn't paint a window hidden behind others, so background screenshots freeze. The log shows the entrance starting only for the pushed message (`appear: <id>`). The easing is unit-tested. Clicking the pill or arrow (smooth scroll) wasn't clicked through. A line on a 1:1 or group chat wasn't seen live, because no chat had unread messages, only channels.

## 2026-11-19: applelook accents and backdrop (Boss: "try different color accents etc and grading")
- **Accent colour** (Settings › Appearance, now the first section): a row of macOS-style dots: System (macOS's accent, indigo on Multicolor; the default), Parley indigo, Blue, Purple, Pink, Red, Orange, Yellow, Green, Graphite. Saved in `Settings.accent`; `theme::accent_colors` works out the readable variants: text/links/dots/ring/primary buttons ≥ 4.5:1 on the window and own bubbles, selected rows keep bright accents under a dark label and darken the others for white. Primary buttons now use the accent (`button_primary`; gpui-component's default was black/white). Tested for every accent, light and dark (`theme::tests`).
- **Background** (Plain/Tinted/Gradient, `Settings.backdrop`): a faint accent wash or gradient on the sidebar, toolbar and (Tinted) list pane; messages and composer stay neutral.
- Selected rows' secondary text is now the full label (85 % white fell under 4.5:1 on blue).
- Fix: the Teams-layout hover bar is the row's last child, so it paints over the row's own content (a code block's box covered it).
- Shots and the contrast table: `target/tmp/shots-applelook/accents/` (`report.md`). Debug overrides: `PARLEY_DEBUG_ACCENT=<name>`, `PARLEY_DEBUG_BACKDROP=plain|tinted|gradient`.

## 2026-11-19: applelook alignment pass (Boss: "fix this ugly aligns")
- **4 pt grid** (`theme.rs`): `SPACE_HALF`/`SPACE_1`…`SPACE_8` = 2/4/8/12/16/20/24/32 px in rems (Zoom scales them). Every gpui quarter-rem padding/margin/gap (`px_3()` = 11.25 px off the 15 px rem) became the matching token app-wide, as did the ad-hoc `px(2.)`/`px(4.)`/`px(12.)` ones.
- **Keylines:** `PILL_INSET` 8 (selection pills, both sides), `PANE_KEYLINE` 24 (list and conversation panes: title, search field, chips, row avatars, section headers, composer, header on the leading edge; times, toolbar glyphs, search field, hover bar, receipts on the trailing one), sidebar 20 = the traffic lights' column (`TRAFFIC_LIGHTS` moved to x 20). Unread dots hang in the 16 pt gutter between pill edge and keyline (`shell::dot_gutter`). Chips are one shared capsule (`shell::chip`, 24 pt), Activity's too, 12 pt under the toolbar.
- **Messages:** the own-message accent bar is gone; rows have 4 pt above and below (the hover fill), a new sender 16 pt more, reactions or not; reaction pills 24 pt with the "+" 8 pt off; the Teams-layout hover bar is pinned to the row's top-right (16 pt over its top edge) on the trailing keyline; the avatar top meets the name's cap height (18 px header line + 4 pt).
- Screenshot runs no longer send read receipts (`PARLEY_DEBUG_SEND_DRY` gates `Backend::mark_read`). Shots and measured keylines: `target/tmp/shots-applelook/align/` (`report.md`).

## 2026-11-19: "applelook" experiment: a Mac-native UI rework (branch `0xSeb/applelook`, not for merge unless Boss likes it)
- Plan, token table with contrast figures, wireframe, signature and critique: `target/tmp/shots-applelook/plan.md`; before/after shots (light and dark: group chat, channel thread, Activity, Calendar, Settings; meeting dark) in `target/tmp/shots-applelook/{before,after}/`; the design review of the result in `target/tmp/shots-applelook/review.md`.
- **Window:** transparent title bar, traffic lights inline in a 52 pt toolbar row (`TitlebarOptions { appears_transparent, traffic_light_position }`; not `app_owns_titlebar_drag`, see 2026-11-23 window dragging), empty toolbar space drags the window and double-click zooms (`shell::drag_area`). `WindowBackgroundAppearance::Blurred` behind a translucent sidebar; opaque when Reduce Transparency is on (`platform::reduce_transparency`). Min size 760 × 480. Full-window pages (signed out, pre-join, call) get a bare draggable strip with the title.
- **Navigation:** the rail became a Mail-like sidebar (Activity/Chat/Calendar/Calls rows with counts, the signed-in person with status, Settings gear), folding to icons under 1000 pt. The pane title and its actions sit in the toolbar over the list; the global search field moved to the toolbar's trailing edge (⌘E and ⌘F).
- **Theme** (`theme.rs`): semantic light/dark tokens (label #1D1D1F/#F5F5F7, secondary #636366/#A1A1A6, every pair ≥ 4.5:1), the system accent (`platform::system_accent`: `NSColor.controlAccentColor`, or Parley indigo on "Multicolor"), 15 px rem so gpui's steps land on the macOS styles (11/13/15/17), message text 14 px (uiscale's 15 px was Teams' browser size).
- **Lists:** accent-filled selection with white text, hover wash, unread = leading accent dot + bold (the row tint is gone), capsule filter toggles ("Meeting chats" → "Meetings" to fit one line), 32 pt sidebar rows.
- **Signature:** the presence halo (`shell::presence_halo`): a 1.5 px ring in the presence colour around 1:1 avatars and "me"; offline has no ring.
- **Conversation:** bubbles are the default layout (Teams layout still in Settings), 16 px corners; the hover bar is a floating capsule with 28 px buttons; the composer is a pill with an accent Send.
- **Settings:** a separate "Parley Settings" window (Parley ▸ Settings…, ⌘,, the sidebar gear, Activity's "Notification settings"; `settings_window.rs`), fixed size, drawn through the shell. `main_window()` skips it wherever the code looked for "the first window".
- **Menu bar:** Parley (About, Settings…, Hide, Quit), File (New Section, Close Window ⌘W), Edit (Undo/Redo/Cut/Copy/Paste/Select All, Find… ⌘F), View (Activity ⌘1, Chat ⌘2, Calendar ⌘3, Calls ⌘4, Search ⌘E, zoom), Window (Minimize ⌘M, Zoom, Bring All to Front).
- **Meeting:** the toolbar is a dark capsule (#2A2A2C at 92 %, 1 px rim) floating 20 px over the stage's bottom; the stage keeps clear of it; device, More and React menus open upward; Leave is a red pill; the raised-hands banner moved to the top. The capsule also shows in the lobby (Leave stays reachable).
- **Verified:** build, tests, screenshots above (private instances, own PID only; the meeting run joined the dev meeting with the app's 60 s auto-leave, killed after 75 s).
- **Not verified:** window dragging/zoom by hand, the menu shortcuts by keystroke (no click-through; they are bound and listed), a non-Multicolor system accent, Reduce Transparency, the compact sidebar width, device menus opening upward (not opened in a run). Opening a chat in a screenshot run sends our own read horizon, as before this branch. Calendar dropped its duplicate in-page title (the toolbar has it).

## 2026-11-19: in-meeting screen like Teams (toolbar, device menus, grid, panels)
- Merged dev (uiscale) in: its composer (icons in the box, no hint line) replaces this branch's hint truncation; the hover bar keeps uiscale's sizes, sits above the row and keeps the quote icon. Meeting chat panel re-shot after the merge: `target/tmp/shots-callui/chat-after-merge-dark.png`.
- **No search bar in a call:** the call screen hides the top search bar, and the window title shows the meeting's name (cleared when the call is minimised or ends).
- **Toolbar** (`app/src/call/bar.rs`): timer on the left; Mic ⌄, Camera ⌄, Share | Chat, People (with the count), Raise, React, More in the middle; a red Leave with the phone icon on the right. 64 px wide buttons, 22 px icons over 13 px labels, a separator between the groups; the open panel's button is tinted and underlined. The back chevron moved into More ("Back to chats").
- **Mic and Camera menus:** Speaker and Microphone radio lists (Mic), the camera list (Camera), and the Noise suppression / Echo cancellation switches (still opt-in). A choice applies to the running call and is saved (`CallSettings` event → shell; the shell pushes settings-page changes back). New live switching: `CallHandle::set_devices` → `Running::set_devices` → `audio::Controls::devices`, the media thread reopens the devices on the next frame (like the echo cancellation switch); `CallHandle::set_camera_device`, and a running camera restarts on the new one. A saved device that is gone shows System default as chosen.
- **Grid:** the columns × rows that give the largest 16:9 tiles (10 people on a tall stage is 3 × 4, not 4 × 3), 6 px gaps, 8 px padding, last row centred. With 3 or more people our own tile is in the grid, first; the floating self view is only for 1:1. Avatar tiles: the photo at about 0.38 of the tile height (up to 200 px); without a photo, initials on a dark indigo circle (not the theme's pale fallback). Name pill: 14 px, name first, then the muted-mic icon; no "(You)".
- **Panels:** Chat and People are 380 px, in the app's theme, with a 20 px "Meeting chat" / "Participants" header and a close X. The meeting chat hides the conversation's own header (`ConversationView::headerless`). People: "Type a name" filter, raised hands, lobby, a folding "In this meeting (N)", 48 px rows with 32 px avatars, "Organizer" under the meeting's organiser (from the join link's `Oid`), mic state on the right.
- **Shared chat fixes** (small edits in uiscale's files): the hover bar sits above the row (it covered the sender's avatar) and Quote is the quote icon instead of a large "99".
- **Verified** (debug build, private instance, dev meeting, our own probe endpoints with the test pattern camera, each run under 2 minutes and left): toolbar, Mic and Camera menus, More, Chat and People panels, 2 (floating self view), 3, 6 and 9 tiles, light and dark: `target/tmp/shots-callui/`. Leaving restores the search bar and clears the title.
- **Not verified:** a real device switch during a call (the menus were opened, no device was picked: it would reopen Boss's audio devices); the hover bar in the panel (no hoverable message in the dev chat); a true 1-tile shot (other endpoints of our account were in the dev meeting during the runs, not started by these runs). No recording dot (we don't know the recording state yet). Others invited is skipped (no cheap invitee list).
- Tests: grid choice (3 × 4 on a tall stage, centred last row, never smaller than the square grid, all window sizes). `cargo test --workspace` and `cargo build -p parley` pass with no warnings.

## 2026-11-19: "Rough Agenda" yellow highlight: not a rendering bug
- The yellow behind "Rough Agenda" in the meeting-chat screenshot came from the search-hit marking: the shot was opened with `PARLEY_DEBUG_OPEN=jump:Rough Agenda`, which opens the chat as a search result and marks the query (`search::mark_terms`, only reached from `open_message_hit`). A read-only GET of the message (chat service `/messages`) shows plain `<p>`/`<ul>` HTML, no span, mark or style; opened directly (`PARLEY_DEBUG_OPEN=<conv id>`) nothing is marked.
- Test: the anonymised agenda renders without `<mark>`, `background` or `style=`. No behaviour change.

## 2026-11-19: app-wide size scale (text, spacing, icons, avatars)
- **Audit:** every `px()`, text, icon and avatar size in `app/src` (call UI excluded) is in `target/tmp/shots-uiscale/audit.md`: five avatar sizes for one role (chat list and rail were 48 px), ~70 fixed `px()` lengths that ignored ⌘+/-, off-grid 5/6/10/14 px spacing, ad-hoc 10–24 px text.
- **One scale** in `theme.rs`: `TEXT_BODY` (15), `AVATAR_SM/MD/LG` (24/32/40), `ICON_TOOLBAR` (20) with `toolbar_button`; text and spacing use gpui's rem steps (documented there). `avatar::sized` puts every avatar on it with two-letter initials (a custom `Size::Size` clipped them to one). Fixed lengths are now rems, so they zoom; spacing snapped to 4/8/12/16/24. Hairlines and radii stay px; `prejoin.rs` and `share_picker.rs` untouched (call flow).
- **Contrast:** secondary text is Teams' #616161 (light) / #adadad (dark), 4.5:1 or better; list bullets use the body colour.
- **System lines** (calls, recordings, transcripts, membership) sit left like Teams: an icon in the avatar column, the time, the text. Consecutive identical ones show once ("Meeting recording available" twice). Channel thread cards keep the centred notice.
- **Composer:** emoji, GIFs/stickers and a new Send button sit inside the box at 20 px; the hint line under it is gone (the Send tooltip has the Enter/Shift+Enter hint), so nothing clips when narrow.
- **Chat header:** title 18 px semibold (like the list header), avatar 32 px; both headers 56 px.
- Not done: gpui-base's list items keep their 0.25 em gap and bullet glyph size (no style hook); images already share one rule (`richtext::fit_image` for inline and attachments; cards cap at 560 px).
- Screenshots (private instance, light and dark, before/after): `target/tmp/shots-uiscale/` (meeting chat, group chat, a second group chat via `jump:Atlantis`, chat list in each, Activity, Settings; no channel post: that hit opens a group chat, so thread cards are **not verified** visually). Test: repeated system lines collapse. `cargo test --workspace` and `cargo build -p parley` pass with no warnings.

## 2026-11-19: composer extras: GIFs, stickers, @team/@channel/@tag/@Everyone, Translate
- **Policy:** the tenant's messaging policy (`effectivePolicies`) is fetched once at start (`Backend::policy`); GIFs, stickers and Translate show only when it allows them.
- **GIFs and stickers:** a sticker button next to Emoji opens a "GIFs | Stickers" popover (`app/src/gif_picker.rs`): "Search Giphy" with a 3-column grid (results for "hello" until you type, 350 ms debounce, "Powered by GIPHY"), and the 12 built-in sticker packs as chips. A pick sends at once, like Teams (into the thread being replied to, if any). Verified live: a GIF and a sticker sent to `48:notes` render, then both were deleted (`probe sendfun`).
- **Group mentions:** `@` in a channel offers the team, its channels (this one first) and its tags (CSA `tagCards`), then people; in a group chat, Everyone. The mention payload (`mentionType` team/channel/tag/everyone with the right `mri`) matches real messages from the cache; **not verified live** (never posted outside `48:notes`). `Draft.mentions` now carries `chat::Mention`.
- **Translate:** foreign-language messages from others (`languageStamp`) get Translate in the message menu; the translated text replaces the body with "Translated · See original" under it (toggle back). Chat route verified live in the UI (French 1:1, dark screenshot); the channel route is **not verified**. Always into English for now (`shortcut:` comment).
- Dev aids: `PARLEY_DEBUG_COMPOSE=<text>` starts the composer with that text (e.g. `@` for the mention list); `PARLEY_DEBUG_SEND_DRY` now also suppresses typing notifications.
- Screenshots (private instance, light and dark): `target/tmp/shots-composextra/` (`gifpicker-light`, `stickers-dark`, `notes-light/-dark`, `mention-channel-light`, `mention-group-dark`, `translate-menu-light`, `translated-dark`).
- Tests: policy, GIF and translation parsing, sticker URLs and HTML, language stamp, tag cards, group mentions. `cargo test --workspace` and `cargo build -p parley` pass with no warnings.

## 2026-11-19: channels: private/shared icons, Files tab, channel and team info, Join a team, Leave team

- Teams tree: a lock after private channels, a people icon after shared ones (also in the channel header). Channels with `isMember: false` are left out like Teams (hidden standard channels; private/shared ones we're not in); General always shows. `csa::Channel::kind`, `is_shown`.
- Channel header: Posts and Files tabs and a Channel info (ⓘ) button. Files (`app/src/team_pages.rs` `FilesView`): the channel's SharePoint folder through Graph, folders first, Name / Modified / Modified By, breadcrumb, folders open in place, files open in the browser (only `is_safe_link` URLs), a Download button saves to ~/Downloads (quarantined, `name (1)` if taken), "Open in SharePoint".
- Info panel (right side, read-only): channel info (name, kind, team, description, our notification settings from NSS, members with Owner/Guest); team info from the team's right-click menu (public/private, our role, description, channels with hidden ones marked, members, total count).
- Join a team: "+" on the "Teams and channels" header opens a page of suggested teams with search and a "Join a team with a code" card. Leave team: team right-click, with a confirmation, then a resync.
- Fix found while testing: the channel header read the conversation view during its own render (gpui panic on opening any channel); it now gets the conversation id.
- Dev aids: `PARLEY_DEBUG_OPEN=files:<channel id> | info:<channel id> | teaminfo:<team id> | tab:join | expand:<team name part>` (the last also sets the Channels filter and scrolls to the Teams section).
- Verified live (read-only, private debug instance, `target/tmp/shots-channels/{tree,files,channel-info,team-info,join}-{light,dark}.png`): the tree icons and membership, a shared channel's Files tab, channel info with 4 members and its notification settings, team info (68 members), the suggested teams. See protocol.md "Teams and channels".
- **Not verified live** (writes others would see): join a public team, request to join a private one, join by code, leave team. Their requests come from the official client's bundle, not the HARs; the leave body has a unit test. The file download was not run (a GET, but untested). Not done: team/channel settings editing, channel tabs other than Posts/Files, Teams' file actions beyond open and download.
- Known limit: the cached sidebar written by older builds lacks `accessType` and `membershipSummary` until the first sync, and the info panel keeps the team it was opened with; team info opened that early says "Team" and counts the listed members (43 for ER Clubs vs 68 in the summary). Reopening after the sync is right.
- Tests: `channel_kinds_and_hidden_channels`, `files_sorted_folders_first_with_modified_by`, `members_owners_first`, `team_cards_from_suggested_and_find`, `leave_is_a_membership_update`, `modified_dates_like_teams`, `notification_lines`.

## 2026-11-19: message menu: Save, Forward, Pin, Mark as unread; Saved page

- The message menu (right-click, or "…" on the hover bar) now has, like Teams: **Save this message / Unsave this message**, **Forward**, and in chats (not channels) **Pin / Unpin** and **Mark as unread**.
- **Save** works like the web client: our hidden `star` reaction on the message plus a copy in `48:starred` with a `starred` property pointing at the original; unsave removes both. The `star` reaction is never drawn. **Saved page**: avatar menu → Saved (`PARLEY_DEBUG_OPEN=tab:saved`): sender, time, text, chat or channel; a click opens the message in its chat; the bookmark unsaves.
- **Forward**: "Forward this message" dialog (`app/src/forward.rs`): To (chats and channels by title, every typed word must match), Add a message, the original quoted, Cancel / Forward. One target (Teams allows several). The server posts the Forward card itself (`POST …/messages/forward`).
- **Pin**: the newest pinned message shows in a bar over the messages (pin icon, sender, text, "N pinned" when more, unpin button); a click jumps to it. shortcut: the bar is read when the chat opens and after our own pin/unpin, not on others' pin pushes.
- **Mark as unread** from a message: the existing `consumptionHorizonBookmark` call (verified in M7 via the chat list's Mark unread) with that message; the chat list shows the chat unread.
- Verified live (2026-11-19, Boss's `48:notes` only, all restored): save then unsave of "hello world" (`48:starred` back to Boss's 2 earlier saves, `star` users empty again); pin then unpin (pin bar empty again); forward of "hello world" into `48:notes` with a note (posted as a Forward blockquote, then deleted). Screenshots: Saved, pinned bar, message menu and the Forward dialog, light and dark, in `target/tmp/shots-msgactions/`.
- **Not verified live:** pinning in a shared chat (same endpoint as in `48:notes`, but others would see it), forwarding into another chat or a channel (same call, other `targetThreadIds`), the Forward dialog's send button clicked through (debug key events don't type into gpui inputs; the call behind it is the one verified with the probe), and message-level Mark as unread (no live write done).
- Received forwarded messages still draw as a plain quote, without Teams' "Forwarded" header.

---

## 2026-11-19: thread summary like Teams, dates in opened threads, numbered lists, card previews

- Collapsed channel threads: Teams' "Open N replies from X, Y" link (names once each, at most three, then "and N others") over the latest reply only (it showed two under "Show N earlier replies"), and Teams' "Reply in thread" footer with our avatar (was "↩ Reply"). Matches `teams-thread-dark-2.png`. Test `thread_summary_names_repliers`.
- Opened threads: a date divider inside the card where a reply starts a new day; the header under it shows only the time. Collapsed threads have none. Test `opened_threads_have_day_dividers`.
- Numbered lists split for their inline code keep their numbers: `Block::Numbered` items, the app draws the number in a hanging column (honours `<ol start>`). The `shortcut:` in `split_list` is gone. Found live: Teams puts `\r\n` before `<ol>`/`<ul>`, so `split_list` never saw the list and it stayed whole, where the HTML view drew items with inline code as empty grey bars (DevOps Chat, Marius 05/11 "Shell CCTV pilot": bullets 1 and list items 1–2 were blank). Now trimmed. Test `split_numbered_list_keeps_its_numbers` (with that live shape, anonymised).
- Selection across split pieces: works with no change. gpui-component's `Root` gives the whole window one text-selection scope, so one drag selects across the paragraph, bullet and numbered views of a message (`selection-across-views-light.png`). This corrects the earlier note "across pieces it doesn't". Not checked: the copied text (the drawn list numbers aren't selectable, so a copy has no "1." markers).
- Chat list preview of an Adaptive Card message (Workflows posts: an empty `InputExtension` span in the body, the card in `properties.cards`): card title then summary, not blank. Test in `message_preview` (live shape, anonymised).
- Code blocks: numeric HTML entities (`&#9532;`, `&#x2500;`) and more named ones are decoded (RouterOS box drawing came through as text). Test `code_block_entities_decoded`.
- Dev aid: `PARLEY_DEBUG_CLICKS` gains `drag:x1,y1,x2,y2` and `scroll:x,y,dy`.
- Verified (private debug instance, `target/tmp/shots-threadpolish/`): `summary-{light,dark}`, `dividers-{light,dark}`, `numbered-fixed-{light,dark}` (`numbered-before-fix-*` show the blank items), `selection-across-views-light`. Read-only; nothing was posted. No new endpoints.
- Not verified: a card preview in the live chat list (unit test on the live shape only, no screenshot); the divider shots predate the time-only header under a divider.

## 2026-11-19: chat management (mute, hide, pin, rename, people)
- **Row menu** (chats): Pin / Unpin (the Favorites folder, already the first section), Move to <custom section>, Mute / Unmute, Mark as read/unread, Hide / Unhide, Copy link. Channels get Pin / Unpin too.
- **Header** (`app/src/chat_manage.rs`, a small entity the conversation view draws): a pencil after a group chat's title (inline rename box, Enter saves, focus loss cancels), the member count button (Teams' people icon + number), and "…" with the same menu as the row. The count opens a People panel: members (you marked "(You)"), a remove ✕ on the others (asks first), Add people (Substrate people search, click to add), Leave (asks first; the conversation closes).
- **Muted chats** keep their unread state but show it quietly (no tint, bold or dot) and have a bell-off icon; they already didn't notify or count in the badge.
- **Hidden chats** (Hide) leave the Chats list until a newer message arrives; "Show hidden chats" in Settings shows them, with Unhide in the menu.
- Verified live (per-user, restored): hide/unhide on `48:notes` and on an old quiet group chat (`unpinnedTime` set, CSA `hiddenTime` appears; after unhide the property and CSA fields are gone, exactly as before). Mute, pin, mark unread were verified earlier (M7).
- **Not verified live** (others would see them, and the requests are not in the HARs): rename (`threads/{id}/properties?name=topic`), add/remove member and leave (`threads/{id}/members/{mri}`). Built from the skypeweb API shape; see `docs/protocol.md`. Teams' "Include chat history" choice when adding people is not offered (we send no `shareHistoryTime`).
- Screenshots (private instance): `target/tmp/shots-chatmgmt/` (header, people panel light/dark, row menu dark, rename box).
- Tests: `csa::tests::hidden_until_the_next_message`.

## 2026-11-19: message text no longer lost, spacing like Teams, "Edited" in the header, video tiles

- Boss: "the messages are not spaced correctly on parley compared to teams it does not make reading easy." Group chat, Tristan 12:19: the second paragraph ("**TL;DR** … `/tmp` …") drew as an empty grey bar, the two bullets below it were all bold, gaps were uneven and "Edited" floated between paragraphs and reactions.
- Cause (cached message, same content as the GET): our HTML was complete. gpui-base's HTML view gives every "inline flow" paragraph (inline code, or an image beside text) the same element id `"p"` (HTML has no source spans), so two such paragraphs in one view share layout state: one drew empty (only its code background) and leaked its bold into the other.
- Fix (no change to the crate): `richtext::blocks` cuts the HTML at top-level elements so no piece holds two flow paragraphs, and splits a list whose items have inline code in several places. Each piece is its own `TextView`, drawn with no gap between them. Plain paragraphs stay in one view, so selection across them still works; across pieces it doesn't. Known limit: a split `<ol>` restarts its numbering (`shortcut:` comment).
- Spacing: paragraph gap 0 (Teams' `<p>` has no margin; its blank `<p>&nbsp;</p>` lines make the gaps), line height 1.43 (Teams' 20/14), 6 px only around quotes and code blocks. "Edited" sits next to the time in the header; a message without a header (same sender) shows it above its text, like Teams.
- Video (Muhammad Khan 09:06): `<video itemtype=".../AMSVideo">` was dropped by the HTML view. It's now a tile: the AMS `views/thumbnail` JPEG fitted to 400×300, then "▶ Video 0:09", both linking to `views/video` (opened in the browser via `is_safe_link`). See protocol.md "Short videos in messages".
- Tests: `inline_code_paragraphs_get_their_own_views` (the live shape, anonymised: nothing dropped, the bold paragraph and the list in separate views), `list_with_code_in_several_items_is_split`, `ams_video_becomes_a_tile`.
- Verified (private debug instance, `target/tmp/shots-msgspacing/chat-{before,after}-{light,dark}.png`; Tristan's 6-block message is the multi-paragraph case. `PARLEY_DEBUG_OPEN=jump:Atlantis` didn't navigate, so the `long-*` shots show the same chat): the TL;DR line and `/tmp` are drawn, the bullets are normal weight, the list sits one blank line from the text like Teams, "Edited" is in the header, the video shows its thumbnail. Read-only; nothing was posted.
- Not verified: whether `views/video` plays in the browser (it's 401 without the AMS cookie; Teams web sets it with `POST /v1/skypetokenauth`). No play-button overlay on the thumbnail (the HTML view can't stack them).

## 2026-11-19: Teams message links open in the app

- Clicking a Teams deep link in a message (`/l/message`, `/l/chat`, `/l/channel`, `/l/team` on `teams.microsoft.com` or `teams.cloud.microsoft`) now opens that chat or channel in Parley and jumps to the message (the existing search/Activity jump: expands a reply's thread, pages older history, highlights). Links to conversations we don't have, and anything else, still go to the browser; meeting links keep the join flow. In the call's meeting chat panel they go to the browser (opening a chat would hide the call).
- `links::target` parses them, unit-tested (both hosts, encoded/plain, with/without `parentMessageId`, rejects meetings, new-chat links, other hosts, http). Dev aid: `PARLEY_DEBUG_OPEN=link:<url>` runs the same handler as a click.
- Verified: private instance with Boss's example link (Alerts › Infra Alarms - Prod, message 1795084568018) opened the channel at the 11:36 Workflows post (`target/tmp/shots-msglink/channel-message.png`). Not verified: a real mouse click in a message (same handler, via `OpenLink`), a channel reply link, a link to a message older than the cached window.

## 2026-11-19: channel replies grouped under their post again; inline images in one box

- Boss: "threads answers are not properly put under the main message and image scaling should be all to the same max size". Alerts › Infra Alarms - Prod: a Workflows alert card with 9 replies showed each reply as its own post, out of order, with full-width screenshots.
- Cause (read-only GET + the cache): `GET …/messages` gives every reply `rootMessageId`, but a Trouter push has `rootMessageId: null` and only `conversationLink …;messageid={root}`. The 6 replies that arrived by push were cached that way, so `thread_rows` made each its own thread (keyed by its own id, which also sorted them oddly). Replying to one of them would also have posted to the wrong root.
- Fix: `Message::thread_root` (teams-core) falls back to `conversationLink`; the thread grouping, reveal/jump and Reply use it. Already-cached rows are fixed with no refetch. Replies whose post isn't loaded still share one card (unchanged).
- Images: `richtext::fit_image` fits every image to `IMAGE_BOX` 400×300 (aspect kept, never up). Inline AMS images get fitted `width`/`height` in the display HTML (the HTML view draws at `width`) and an `image:{src}` link; a click opens the viewer on `imgpsh_fullsize`. Attachment thumbnails use the same box (was 360×240). Chats share the code, so they get it too.
- Tests: `thread_root_falls_back_to_the_conversation_link`, `pushed_replies_join_their_post`, `ams_image_fitted_and_clickable`, `images_fit_the_same_box`, `thumbnails_fit_without_upscaling` updated. `cargo test --workspace` passes, `cargo build -p parley` has no new warnings.
- Verified (private debug instance, `target/tmp/shots-threadgroup/`): channel light/dark: one card, "Show 8 earlier replies", the latest reply, Reply footer, images 400 pt wide; thread expanded (`jump:`) light/dark: replies in order; a scripted click on an inline image opened the viewer at full size. Nothing was posted.
- Not done: Teams' "Open N replies from X" wording and its 1-reply preview (we keep "Show N earlier replies" + the last replies); inline images without width/height still draw at column width; the viewer's ←/→ steps only through attachments, not inline images.

 (⌘= / ⌘+ / ⌘- / ⌘0)
- Zoom like a browser's, 80–200 % in 10 % steps: `theme::Zoom` (a global) scales gpui-component's `Theme.font_size` (16 px) and `mono_font_size` (13 px); its `Root` makes that the window's rem size every frame, so everything in rems (all `text_sm`/`text_xs`, spacing like `px_2`/`gap_1`, inputs, buttons) follows. Actions `ZoomIn`/`ZoomOut`/`ZoomReset` in `main.rs`, bound to cmd-=, cmd-shift-= and cmd-+ (AZERTY), cmd--, cmd-0, plus a View menu (Zoom In, Zoom Out, Actual Size). The level is saved in the settings (`zoom`) by `Shell`'s observer and applied at start; `theme::apply` keeps it across theme changes. The observer also re-measures the chat, Activity and message lists (gpui's `ListState` caches row heights).
- Converted from px to rems so the layout follows: message text (Teams layout, 15 px), reaction pills, Adaptive Card text sizes, chat list rows (64 px), team and channel rows, list pane (320 px) and rail (68 px) widths, top bar and its search box, list and conversation header heights, the conversation header avatar.
- Still fixed px (readable at 80–200 %): avatars in the list and messages, icons, image and card sizes, max widths of messages and search pages, the hover reaction bar, badges (10 px), borders and radii, the call screens.
- Dev aid: `PARLEY_DEBUG_ZOOM=<percent>` overrides the saved zoom and never saves one.
- Verified: unit test `zoom_steps_and_clamps`; `cargo test --workspace` and `cargo build -p parley` clean. Private instance screenshots in `target/tmp/shots-zoom/`: `zoom-80.png`, `zoom-100.png`, `zoom-150.png` (Notes to self), and `keys-130.png` from real key events through `PARLEY_DEBUG_CLICKS` (cmd-= ×4, cmd-shift-= ×1, cmd-- ×2 from 100 %: 130 %, rows re-measured, no overlap).
- Not verified: an AZERTY keyboard for real (both bindings are in place), the View menu by mouse, Calendar/Activity/Settings pages at 200 %.

## 2026-11-19: chat list previews, sync gap after outages, date dividers
- Previews: the CSA `lastMessage` of meeting chats is often a system event or recording, which the list stripped to raw text (Boss saw "1793696778387 8:orgid:…" for an `AddMember`). `shell::message_preview` now goes through `richtext::display` like the conversation: notices as their text ("Tyron … added … to the chat.", "Meeting recording available"), cards as their text, HTML stripped. Live pushes use it too (system events now update the preview; notifications are still only for real messages).
- Sync gap: `sync_messages` now asks the server for messages since a `synced:{conv}` mark (kv), the newest message *fetched from the server*; Trouter pushes are still cached but no longer move it, so a push right after an outage or reconnect can't hide the messages missed before it. Caches without the mark fall back to the newest cached message once a first fetch happened (as before), else a first fetch.
- Date dividers: chats get Teams' centred divider ("Today", "Yesterday", "9 November", "31 December 2025" for other years) above the first message of each day, which also starts a new header; the header then shows only the time, like Teams. Channels are unchanged.
- Verified: unit tests `previews_match_the_conversation`, `pushes_dont_move_the_sync_mark`, `day_dividers`; `cargo test --workspace` and `cargo build -p parley` clean. Private instance screenshots in `target/tmp/shots-groupmsgs2/`: `unread.png` (US Cluster preview now reads "Tyron Jardine added … to the chat.", recordings read "Meeting recording available"), `group.png` (Today divider), `days2.png` (9 November divider, times only).
- Not verified live: an actual Trouter outage (covered by the unit test only). Not done: dividers in channel threads.

## 2026-11-19: quoted replies and code blocks drawn like Teams
- Boss: "we are missing some UI design eg: on quoted messages, code blocks".
- Found (cache, read-only): the official client can send a literal `Display Name` in a quote's `<strong itemprop="mri">`; the MRI is in its `itemid` and the quoted time (ms) in the `time` span's `itemid`. Teams code blocks are `<pre class="language-scss …"><code>` with `<br>` lines, `&nbsp;` spaces and the sender's highlight.js spans (`hljs-keyword`, `hljs-string`…), so colouring needs no new dependency. Details in docs/protocol.md.
- Change: `richtext::blocks` splits display HTML into HTML, quote and code blocks (`to_display_html` no longer rewrites the quote author). The conversation draws a quote as a bordered card with an accent bar and "Name  dd/mm/yyyy HH:MM" (name from chat members or senders by MRI, else the quote's own), and code as one bordered block: header with code icon, language label ("SCSS") and a Copy button, numbered monospace lines, preserved blank lines and spaces, hljs colours (light and dark), horizontal scroll for long lines.
- Verified: unit tests `quote_block_sender_and_time`, `code_block_lines_language_and_highlights`, `composed_code_block_splits_newlines`; `cargo test --workspace` passes. Before/after screenshots, light and dark, of a real quote (Tristan) and a real SCSS block (Karim): `target/tmp/shots-msgstyle/` (gitignored).
- Not verified: the Copy button click (no click test run); language labels beyond a simple rule ("plaintext" → "Plain text", ≤4 letters upper-cased, else capitalised), so e.g. "javascript" shows "Javascript" not "JavaScript".

---

## 2026-11-19: group chats missed messages and showed a junk control row
- Boss: in a group chat created today, Parley showed only the newest message plus "Chat updated (MemberConsumptionHorizonUpdate) · 01/01/1970 01:00"; Teams shows two system rows (member added, renamed) and an earlier message with an @mention.
- Found: a read-only GET of the chat's history (`startTime=1`) returned all four messages, so nothing was dropped by the server, the mention or the type. The cache held only the two Trouter pushes (David's message and the id-less horizon update stored as id 0) and no cursors: the pushes arrived before the chat was ever opened, so `sync_messages` took the newest cached id as "already synced" and fetched only newer messages, and scroll-back had no cursor.
- Fix: `Store::has_cursors`; `sync_messages` ignores cached messages until the first fetch (which always saves cursors), so such chats repair themselves on the next open. `Message::is_control` (`Control/*`, `MemberConsumptionHorizonUpdate`) is dropped on push and in `upsert_messages`; `Store::messages` skips old id-0 rows. Member added/removed/left and renames now read like Teams with names ("A added B and C to the chat.", "A changed the group name to X."), drawn as muted left-aligned rows with an icon and no time.
- Verified: unit tests `member_events_use_names` (anonymised live shapes), `control_messages`, `control_messages_not_stored`, `has_cursors_marks_first_fetch`. Private instance on that chat: both system rows, Tristan's 11:15 message with the mention, David's 11:29, no junk row (`target/tmp/shots-groupmsgs/after-dark.png`; `before.png` is Boss's screenshot).
- Not done: the "Today" date divider Teams draws above the first row. Not verified: DeleteMember/MemberLeft content shapes (assumed to match AddMember). Still open: a chat that was synced long ago and then gets a push after a Trouter outage would skip the gap the same way (no resync on reconnect).

## 2026-11-19: chat list unread marker, conversation header avatar

Boss: bold alone didn't show unread rows well enough, and the header had no picture.
- Unread rows (chats, meetings, channels in Favorites and custom sections, and the Teams tree's channel rows) now get a faint accent tint (`primary` at 8 %, under the hover and selected colours, so selection still wins) and an 8 pt accent dot at the right edge beside the time. Bold kept; the Teams tree's channel rows are now bold when unread too.
- The conversation header shows a 32 pt avatar left of the title, reusing the chat list's avatar logic (`picture_avatar`, pulled out of `row_avatar`): the photo with presence dot for 1:1, the composite for group chats, the team picture for channels (channels outside the list sections fall back to their team via the sidebar). Built in `update_conversation_subtitle`, so presence changes refresh the dot.
- Verified: private-instance screenshots in `target/tmp/shots-listunread/` (unread filter light and dark, 1:1 light, group dark, channel light). Not verified: a 1:1 header with a real photo (the captured 1:1 partner has none), and the tint next to a selected unread row (opening a row clears its unread, so they rarely meet). The Teams tree only knows unread for channels that are also in a list section (unchanged limit).

## 2026-11-06: late join to a running share (keyframe on a changed MP request)
- Boss: joining a real call while a friend shared from the official client, the stage stayed on "Loading <friend>'s screen…"; the camera worked; a share started after the join worked. Unified log of the three joins: one VideoToolbox decoder per call (the camera), never one for the share.
- Found (live, dev meeting, probes): on a late subscription the MP sends the sharer a new `controlVideoStreaming` without `KeyFrame` and forwards nothing until the sharer's next keyframe; the late viewer's PLI/FIR are ignored until then (tried every 1 s, PLI and FIR: 0 reached the sharer, so that change was dropped). The web client's Chromium senders keyframe on every changed request unless `KeyFrame=0`; ours only on `KeyFrame=1`. Details: docs/calling.md §26, docs/protocol.md.
- Fix: `camera::wants_keyframe` (a changed request with no `KeyFrame` or `KeyFrame=1`) for the share and the camera. `PARLEY_DEBUG_SHARE_NO_REFRESH=1` turns off quality refreshes (a test aid: an official-like sender).
- Verified: unit test `a_changed_request_asks_for_a_keyframe` (and the updated `parses_layer_requests`). Live: an official-like probe sharer with an early and a late viewer: before, the late viewer got no packet for 45–50 s (3 of 3); after, it decoded within ~7 s, and a late private app showed the share. Every probe and app left. Evidence: `target/tmp/shots-latejoin2/` (gitignored).
- Not reproduced: Boss's direction. With Boss sharing from the official Mac client in the dev meeting, a late private Parley and a late probe both decoded within 5–12 s. The friend's call differs in something unknown (tenant or guest, platform, network); the receive path is unchanged.

## 2026-11-06: frozen screen share after a re-share
- Boss: his friend (official client) saw the shared screen frozen on a 10:33 menu-bar clock while it was 11:04. Cause, from macOS's unified log of that call (replayd and VideoToolbox lines for our process): share 1 captured and encoded normally until Parley's own Stop sharing at 10:33:56; the three re-shares after it (10:52, 10:52, 11:03) all ran at exactly 100 kbit/s and 5 fps, the target before the MP's first request. The MP never asked for them, so all their frames were dropped and the viewer kept share 1's last frame. The earlier "transparent Ghostty" share fits the same pattern. Details: docs/calling.md §15 "Frozen share after a re-share".
- Fix: the media thread keeps the MP's last share request for the whole call and starts each new share with it (sent at once, keyframe first; a new request still replaces it). Every share stop and error path now logs at warn (SCK stop, `updateConfiguration`, encode and encoder-output errors, `VTSessionSetProperty`, a share still unasked after 50 frames). `probe share-bench` now stops and prints when SCK stops. `PROBE_KEEP_SHARE=1` makes a `--watch` probe stay subscribed to its first share through stops. `tools/share-test-window.swift --clock` draws the time, titled "Parley share test (clock)".
- Verified: unit test `a_reshare_resumes_the_last_request`. Local 300 s `share-bench` of the clock window: the decoded clock advances throughout, 0 encoder errors. Ruled out from the logs: SCK stopping, display sleep or lock, encoder errors, bandwidth, a full channel. Live in the dev meeting, with two probes and the viewer kept subscribed: before the fix, a re-share the MP did not ask for sent 0 frames (target 100 kbit/s, while the MP sent 10 PLI/FIR for it). After the fix, re-shares the MP did not ask for reached the viewer: its decoded clock moved 11:47:16 → 11:47:32 → 11:47:41. Every probe left. Evidence: `target/tmp/shots-frozenshare/` (gitignored).
- Not verified: the official client as the viewer, and why its share stage did not close at the 10:33:56 stop. The dev meeting was busy with other workers' shares, so some runs were confounded.

## 2026-11-06: share takeover (one presenter at a time)

**Why:** Boss: when his friend shared and he started sharing before the friend stopped, he saw a frozen image of the friend's share (Teams takes over: the other share stops, ours shows).

**Found (live, two probes, dev meeting):** the MP flips the old presenter's share stream to `recvonly` in the roster (server-side, keeping its `mdRequestId`) and sends nothing else; the old presenter must notice and stop. We never did: A kept capturing and sending, still saying "You're sharing". The web client detects it from the roster (`checkOwnSharingStreamTakenOverViaRoster`, docs/calling.md §25).

**Code:** `Endpoint::share_request` (`mdRequestId`), `Call::share_taken_over` (our stream echoes our last request without sending) → the backend stops the capture, sends the stop and shows "Sharing: someone else started presenting"; `calling::presenter` hides remote shares from our stage while we present; `VideoStage::frame` drops a frame whose CSRC is not the shown source (a presenter change on mid 11 no longer shows the previous sender's last frame); the call's end reason is logged. Tests `share_takeover_from_the_roster`, `presenter_on_the_stage`.

**Verified:** live with private debug instances and probes in the dev meeting (shots and logs in `target/tmp/shots-takeover/`): app A taken over by probe B stops sharing and shows B's share; app B taking over from probe A shows no frame of A's. `cargo test --workspace` passes, `cargo build -p parley` no warnings. **Not verified:** the official client on either side (Boss's case had a friend on official Teams). Note: `PARLEY_DEBUG_OPEN=call:dev` leaves after 60 s by design. Another worker's endpoint was sharing in the dev meeting during runs 3–5, so our runs briefly took over its share.

## 2026-11-06: no audio packets while muted
- Boss: "don't send audio packets while we are muted to save CPU and bandwith". Muted, the call no longer denoises, Opus-encodes or sends mic frames; the RTP timestamp keeps following the 20 ms clock, the sequence number only counts sent packets, and the first packet after unmute has the marker bit (`AudioRtp`). `probe call meetnow … --mute-for N` mutes for N s. Details: docs/calling.md §24.
- Verified: unit tests (`audio_rtp_after_a_mute_gap`, `tone_is_encoded_and_mute_sends_nothing`); live in the dev meeting, two probe endpoints: muted 90 s = 0 audio packets/s (was 50) and 0.7 % CPU (was 4.0 %), the call stayed up, B heard A's tone again at -22 dBFS right after unmute. Not verified: an official client hearing us after unmute, the app's own mute button (same `set_muted` path).

## 2026-11-06: join any meeting in the app (calendar, meeting chat, meeting links)
- Boss: "I can't join a meeting in the app fix that". In-app join was gated to the dev meeting. Now `calling::meeting_from_join_url` builds the `MeetingRef` from the meetup-join link (thread from the path, `Tid`/`Oid` from `context`, our tenant when `Tid` is missing), and calendar Join, the meeting chat header Join and meetup-join links in messages open the pre-join screen for it (`Shell::join_meeting`). "Join in browser" stays as a secondary button (calendar) / globe button (chat header), and is the only option when no `MeetingRef` can be built (no `Oid`, other hosts, channel meetings). The "In-app join for other meetings comes with video in" tooltip is gone. Details: docs/calling.md §23.
- Verified: unit tests (`meeting_from_join_links`, `meeting_join_routes`); private debug instance: a real past calendar meeting's Join opened the pre-join screen, cancelled; its chat header shows Join + globe; `call:dev` joined the dev meeting alone and left after 60 s. Screenshots in `target/tmp/shots-joinany/` of the joinany worktree.
- Not verified: a real join of a non-dev meeting (by rule), whether scheduled meetings need `meetingData`, clicking a meetup-join link in a message. In the in-call chat panel a meetup-join link does nothing (nobody listens for its join event there).

## 2026-11-05: Parley app icon, logo and menu bar icon

**What:** Boss's reference (two overlapping speech bubbles, white "P") redrawn as clean vector art (`app/assets/parley-logo.svg`), an app icon on Apple's grid (`parley-icon.svg`: white squircle tile, shadow) and `Parley.icns` (16–1024, @1x/@2x via `scripts/make-icons.sh`, committed). `scripts/bundle-macos.sh` copies the .icns and sets `CFBundleIconFile`; a bare `target/*/parley` run sets the Dock / About icon itself (`platform::set_app_icon`). The welcome / sign-in screen shows the logo above "Welcome to Parley". The tray icon is now the logo simplified as a template image (front bubble with the P cut out, back bubble partly visible behind a gap). `docs/assets.md` documents the files, regeneration and tray rules.

**Verified:** bundle built; macOS renders the bundle's icon (NSWorkspace, light and dark) with its own squircle mask, not the legacy grey tile; tray button captured via `PARLEY_DEBUG_TRAY` shot (dark menu bar, with the unread dot) plus light/dark composites; welcome screen in light and dark (run with a scratch `HOME` so no session is found). `cargo test --workspace` passes.
**Not verified:** a real Dock screenshot (Boss's Dock auto-hides, and I didn't switch the system to light mode); the About alert (unchanged code, it shows the app icon).

## 2026-11-05: merged dev (lobby, pre-join, cards) into the in-call work

**What:** `git merge dev` into the raise hand / reactions / meeting chat branch. Both sides kept: `CallCmd::{Hand, React, Admit}`, `CallUpdate::{HandFailed, Reaction, Lobby, AdmitError}`, `CallEvent::{Reactions, Admitted}` and dev's `Ended { sub_code }` with `end_reason`. The call screen has the lobby banner over the stage, the lobby waiting screen instead of the stage, and the People/Chat side panel (the People panel shows the lobby section and the raised hands). The lobby banner's View now also opens People (it no longer only hides the banner). The meeting chat's thread is now set in `Shell::start_call` for any meeting target, because the pre-join screen starts the call later. `docs/calling.md`: lobby §20, pre-join §21, raise hand / reactions / chat §22 (references updated).

**Verified:** `cargo test --workspace` and `cargo build -p parley` pass with no new warnings. Live, private debug instance, dev meeting, alone, under 1 minute per join (4 joins: one ran to the 60 s auto-leave and was then killed, three left on SIGTERM with `call: left`): `prejoin:dev:join` shows the pre-join screen with the camera preview, then joins muted with the camera on. Scripted clicks: Raise lit Lower, put ✋ on our tile, showed the "1 raised hand: You" pill and the People panel's "Raised hands (1)". React showed the five-emoji menu and Like floated up our tile. Chat opened the meeting thread with its composer. People came back. Nothing was posted.

**Not verified:** the lobby banner and its View button live (nobody was in the lobby, same as §20).

## 2026-11-05: About Parley shows again; Sign out (status menu and tray)

**About Parley did nothing:** gpui runs a menu action inside the active window's update, and `about()` updated that same window again (`show_main_window`, then `window.prompt`); a nested update of a window fails with "window not found", silently (`let _ =`). The receiver being dropped was not it (the NSAlert completion just ignores the closed channel), and there is only one window. Fix: `about()` defers to the next cycle (`cx.defer`).

**Sign out:** at the bottom of the avatar status menu, and in the menu bar icon's menu while signed in (`tray::State::signed_in`). It asks first (native sheet: "Sign out of Parley? You'll need to sign in again, MFA included.", Sign out / Cancel). Then, in order:
- leaves a running call (`leave_call_blocking`, as on quit);
- `Backend::sign_out`: shuts its tokio runtime down (sync, Trouter, presence, downloads all stop; later calls on it are no-ops), closes the cache (swaps in an in-memory store: SQLite deletes its -wal by path on close), then `teams_core::session::SignOut::real().run()`: deletes the Keychain item (the same `secret` delete as `probe logout`), everything in `~/Library/Application Support/Parley` except `dev-meeting.json`, and `~/Library/Caches/Parley` (avatars);
- the settings live in cache.sqlite (kv `settings`, there is no settings.json), so they are written back into a fresh cache: theme and preferences survive;
- the shell is rebuilt (`*self = Shell::new`), which finds no session and shows the welcome screen; Sign in there is the normal path (`parley --login`, then `start`). The auto-away loop now stops when its backend is no longer the current one.
A failure is shown (on the welcome screen if the Keychain item went, else in the status bar).
New dev aid: `PARLEY_DEBUG_SIGNED_OUT=1` shows the welcome screen without reading or touching the session.

**Verified:** unit tests: the wipe keeps only dev-meeting.json and removes the cache folder, and is fine with nothing there; tray entries (Sign out only when signed in). The ignored end-to-end test (`cargo test -p teams-core sign_out -- --ignored`, run): a fake session in a throwaway Keychain item, signed out, gone, a second run is a no-op; Boss's `parley-dev` item untouched.
Private debug instances (`PARLEY_DEBUG_MIGRATE_DRY=1`, killed by PID): About Parley clicked through the real app menu (AX, System Events) shows the alert (`target/tmp/about.png`); `PARLEY_DEBUG_SIGNED_OUT=1` shows the welcome screen (`welcome.png`); with Boss's session, the status menu has Sign out (`menu.png`) and clicking it shows the confirmation sheet (`confirm.png`); the instance was killed at the sheet, and `parley-dev` and the cache were checked untouched afterwards. `cargo build -p parley` with no warnings; `cargo test --workspace` passes.
**Not verified:** a real sign-out and sign-in again in the app (it would sign Boss out and need his MFA); the tray item click.

## 2026-11-05: cards in messages (Adaptive Cards, link previews, hero/thumbnail, connector cards)

**Why:** bot, Workflows and connector messages (Grafana alerts, Opsgenie, Leapsome) showed "Card message (cards are not displayed yet)", and Jira/Confluence/YouTube link previews were missing under messages.

**Format** (`docs/protocol.md`, "Cards in messages"): `RichText/Media_Card` carries a base64 Bot Framework activity in `<Swift b64="…">` (its `attachments`); link previews are Adaptive Cards in `properties.cards` on HTML messages. Card images go through the AMS URL proxy (`…asyncgw…/urlp/v1/url/content?url=…`).

**Code:**
- `teams_core::cards` (new): `cards(&Message)` parses both places into one element tree (`Card`, `Item`, `Element`). Kept: TextBlock (size, weight, colour, subtle, wrap, maxLines, alignment), RichTextBlock (TextRuns: bold, italic, strikethrough, link), Image (size, px width/height, person, selectAction), ImageSet, Container (styles as a tint, selectAction), ColumnSet/Column (auto, stretch, weighted, px; vertical alignment; separators), FactSet, ActionSet and card actions, spacing and separators, `isVisible: false`. Hero and thumbnail cards and O365 connector `MessageCard`s (title, text, sections with activity header, facts, images; `potentialAction` OpenUri) map onto the same elements. Unknown elements (Media, inputs, …) are skipped; a card with nothing left is dropped. `markdown()` turns card markdown into CommonMark (single line breaks kept). Only http(s) URLs open.
- `richtext::display`: a `Media_Card` with at least one card is an empty HTML body (the cards are drawn under it); otherwise the old notice stays.
- `app/src/cards.rs` (new): draws cards natively under the message body (bordered, max 560 px): text through the markdown `TextView` (links open in the browser), Teams host-config sizes and spacing, colours from the theme (`Palette.good/warning/attention` added, light and dark). Action.OpenUrl buttons open the browser; Submit, Execute, ShowCard, ToggleVisibility (and connector ActionCard/HttpPOST) are disabled with the tooltip "Open in Teams to use this".
- `conversation.rs`: the parsed cards are cached with the display (`Row.app_cards`) and drawn under the body; Copy text on a card message copies the card's text.
- `ImageCache::resolve_max`: card images larger than 1120 px on a side are downscaled once downloaded (`image` crate, decoders gpui already builds). Opsgenie's 32 px alert icon is a 10000×10000 PNG: without this, opening that channel cost +200 MB (303 vs 102 MB footprint); with it, 111 MB once settled. The one-off decode still spikes memory for a few seconds.

**Verified:**
- Unit tests (12 new): scrubbed real cards from the cache (Workflows/Grafana alert, Opsgenie alert with facts and ShowCard actions, Leapsome birthday, Jira link preview), an announcement banner (skipped), broken Swift payloads, unknown/hidden elements, unsafe URLs, hero, thumbnail and connector cards (spec-shaped: none in the captures or the cache), markdown line breaks, RichText runs, card plain text, image downscaling. Every card message in Boss's cache parses (667 of 668; the miss is the announcement banner).
- Screenshots of a private debug instance, light and dark: Workflows alert channel (markdown lists, links, View URL button, separator, footer), Atlassian ChatOps/Opsgenie alert (proxied icon, linked title, FactSet, disabled Acknowledge/Close/…), Confluence link preview in a meeting chat (icon, title link, "Open in Confluence" enabled, "Preview Page" and "Notify" disabled), YouTube preview in a channel thread. Nothing was sent or changed.

**Not verified:** a full Jira preview header on screen (only its button row; Confluence has the same layout and is fully shown); clicking an OpenUrl button (no click step was run); hero/thumbnail/connector cards against real messages; ImageSet, weighted columns and container styles on screen (unit-tested only). Not done: the chat list preview for card messages still shows the Swift fallback text ("Card - access it on …").

**Note:** the Metal Toolchain was missing for part of this session (`xcrun metal` failed, so a fresh `target/` couldn't build gpui's shaders); this worktree built from an APFS clone of `dev/target/debug`. It has been reinstalled since.

## 2026-11-05: in-call raise hand, reactions and meeting chat

**What:**
- **Raise hand:** Raise / Lower in the call bar (lit yellow while up), `publishState` / `removeState` as the web client (capture a). Hands come from the roster's participant-level `publishedStates` (per user). A ✋ badge shows on tiles and in the participants list. A "✋ N raised hands: …" pill over the stage lists hands in raising order (`typeRank`) and opens People. The People panel also gets a numbered "Raised hands" list. Our button follows what we asked for until the roster agrees (`hands::MyHand`).
- **Reactions:** React opens Teams' five (Like 👍, Love ❤️, Applause 👏, Laugh 😆, Surprised 😮; wire names `like/heart/applause/laugh/surprised`) as `sendMessage` `Reaction`. Incoming `receiveMessage` reactions float up the sender's tile (a gpui animation, 2.6 s; emoji, no artwork). Ours float at once (our endpoint's echo is dropped).
- **Meeting chat:** Chat in the call bar opens the meeting thread (`MeetingRef.thread_id`) in a 360 pt side panel with the normal `ConversationView`. People and Chat toggle (one side panel at a time; People is still open by default). A red unread badge counts others' new text messages while the panel is closed (`chat::counts_as_unread`). The chat view only exists while open, so read receipts go out only then. A test call has no Chat button.
- Code: `crates/teams-core/src/calling.rs` (bodies, `Participant::hand`, `parse_reactions`, `CallEvent::Reactions`, `Call::{raise_hand, lower_hand, react}`); `app/src/call/hands.rs` and `app/src/call/chat.rs` (submodules, so `call.rs` changes stay small); `backend` (`CallCmd::Hand/React`, `CallUpdate::Reaction/HandFailed`); `shell` forwards messages and window focus to the call; `video_stage` draws `tile_overlay`.
- Dev aids: `probe call meetnow [secs] --hand-react` (raise 4 s, like 7 s, heart 9 s, lower 14 s); `PARLEY_DEBUG_SEND_DRY=1` makes `Backend::send` log instead of posting or uploading.
- Docs: `docs/protocol.md` (publishState, removeState, sendMessage, receiveMessage, publishedStates), `docs/calling.md` §22 (§20 before the merge with the lobby work).

**Verified:**
- Unit tests for the payloads and their parsing (raise/lower/reaction bodies against capture a; roster hands and `receiveMessage` from capture d) and for the state (hand order, `MyHand`, floating reactions on the right tile and expiry, the unread rule). `cargo test --workspace` and `cargo build -p parley` pass with no new warnings.
- Live, dev meeting, our own endpoints only, every call under a minute and left: the probe alone (raise → stateId, roster shows the hand, like/heart echoed, lower clears it).
- Live, private app instance plus the probe as a second endpoint, with screenshots:
  - The app's Raise shows Lower, the tile and roster ✋, and "1 raised hand: You".
  - The probe's hand shows on our user (it's per user) and its lower cleared ours too: one hand per user.
  - The probe's ❤️ floats up its "(other device)" tile, and our Like 👍 floats up our tile.
  - Chat opens the meeting thread with its title and composer.

**Not verified:**
- Sending from the in-call chat panel: no message was posted anywhere. The scripted key events don't reach gpui's text input, so even the dry run didn't fire. It is the normal composer and `Backend::send`.
- The unread badge with a real incoming message (needs someone else to post).
- Another person's hand or reactions (only our own endpoints were used).

**Notes:**
- The chat panel uses the app theme (light in light mode) next to the dark stage.
- The React menu covers the top of the side panel while open.
- **Environment:** on 2026-11-05 the Metal Toolchain went missing after an Xcode reinstall, so fresh gpui build-script runs failed. Boss reinstalled it the same day; builds are normal again.

## 2026-11-05: pre-join screen (camera preview, mic level, devices, join muted / with camera)
Join (calendar, meeting chat header) now opens a pre-join screen instead of joining at once (`app/src/prejoin.rs`; the shell keeps it with the meeting it joins and draws it full window, like the call screen):
- The meeting title; a 16:9 camera preview (off by default, Camera switch); a Microphone switch (on by default) with a 12-bar level meter; Microphone / Speaker / Camera dropdowns and the Echo cancellation / Noise suppression switches. These are the same saved settings as Settings → Devices: a change here is saved at once (`PreJoinSettings` → `update_settings`). Then Cancel or Join now.
- **Camera:** the call's own capture (`webcam::Capture`, preview slot, `SelfView`, drawn with `video_tile::picture`), started off the UI thread. Preview only: nobody asks for layers, so nothing is encoded. Turning it off, Cancel and Join now drop the capture (synchronous `stopRunning`); a start that finishes after the switch went off, the camera changed or the screen closed is stopped at once (`Starts`, unit-tested). Picking another camera restarts it.
- **Mic level:** `audio::LevelMeter` (new, teams-media): the mic alone on plain cpal, no processing, nothing sent, open only while the screen shows and the mic switch is on; RMS → -60…0 dBFS fill (`meter_fill`, unit-tested). It **never opens official Teams' virtual device** ("Microsoft Teams Audio", `MSLoopbackDriverDevice`; also when it is the system default): `audio::is_teams_loopback`, unit-tested, also used by VPIO's `io_for`. The speaker is not opened by the pre-join screen.
- **Choices carry into the call** (`Choices::join_options` → `JoinOptions {muted, camera}`, unit-tested): `Backend::start_call(…, muted, …)` sets the media's mute right after it starts (silence from the first frame) and the post-join `updateEndpointState` carries `state{isMuted:true}` (the shape the Mute button already sends; an unmute before the media is up is kept). `CallView` starts with Mute on, and turns the camera on once connected (the path `PARLEY_DEBUG_CAMERA_ON` used). The test call and `call:dev` join directly as before (unmuted, camera off).
- **Verified** (debug build, private instance, `PARLEY_DEBUG_CAMERA=synthetic PARLEY_DEBUG_CALL_AUDIO=silence`, dev meeting only, alone, about 60 s): `prejoin:dev` shows the screen (camera off, mic on with the default mic; the meter stayed nearly empty in a quiet room); `prejoin:dev:join` showed the synthetic bars in the preview with the mic off, joined with `JoinOptions { muted: true, camera: true }`: the post-join `updateEndpointState {isMuted:true}` succeeded (no warning logged), our tile and list entry showed muted and the button read Unmute (both drawn from our local state), the camera came on after connecting, and the call left at 60 s (`call: left`).
- **Not verified:** Cancel and the camera switch by real clicks (the code path is the same capture drop the call uses), the light of the real camera going out after Cancel, the dropdowns by click, the mic meter moving with real speech (not tried, to keep the mic test silent), and another client seeing us muted at join (we were alone; the server's roster value for our endpoint was not checked).
- Build note: Xcode's Metal toolchain is missing on this Mac again (`cannot execute tool 'metal'`); this worktree reused the dev worktree's compiled gpui shaders (a copy of its `target/debug`).

## 2026-11-05: meeting lobby, both sides (admit, admit all, waiting screen, rejection reasons)
- **Protocol** (`docs/calling.md` §20, `docs/protocol.md`): read from the web bundle (refetched, `calling-pluginless-24b5e59cf0d574dc.js`): `links.admit` / `links.admitAll` payloads, the `admitParticipantSuccess|Failure` and `admitAllStatus` callbacks, the roster's `lobby` endpoint key, `callAcceptance.controllerName: "lobby"` for us, and the lobby end sub-codes (5854 denied, 5855 timed out, 5807 lobby full) with Teams' wording.
- **Code:** `teams-core::calling` builders and parsers (unit test `lobby_admit_and_wait` on bundle-shaped payloads), `CallEvent::Admitted`, `Ended.sub_code`, `end_reason`. The call runner tracks whether we wait in the lobby (`CallUpdate::Lobby`) and sends admits (`CallHandle::admit`). Call screen: organiser banner "{name} is waiting in the lobby" / "N people waiting in the lobby" with View, a "Waiting in lobby (N)" section on top of the participants list with Admit and Admit all, the system alert sound when the lobby grows, admit errors in the strip; lobby people are no longer listed as in the meeting. Attendee: "Waiting for someone to let you in" with Leave instead of the stage, timer from admission, the rejection reason in the ended strip. The probe logs `lobby` on `call/acceptance` and admit callbacks.
- **Verified live:** only the organiser side's preconditions (dev meeting, `probe call meetnow 20` and `10`, alone, left with code 0): the admit links are present, `controllerName` is not `lobby`, `participantCounts.lobbyParticipants: 0`, `usersCanAdmitFromLobby: OrganizersAndPresentersOnly`.
- **Not verified:** anyone actually in the lobby, either side, and the UI was not screenshotted with a lobby (no lobby without a second identity). The dev meeting lets the org straight in; a live test needs an anonymous join (not implemented) or a meeting-options change, both need the coordinator's OK. Deny is not implemented.
- Note: the Metal toolchain is still missing, so this worktree built from an APFS clone of `dev`'s `target/debug`.

## 2026-11-05: Reset status fixed (PUT with no body, not DELETE)
- `DELETE /v1/me/forceavailability/` got 401 / 40102. The HARs only have the `PUT`, so I fetched the current web bundle. In `presence-service`, `forceAvailability` exists only as `PUT` (`body: i ? JSON.stringify(i) : void 0`), and its validator accepts an empty body. So the reset is the same `PUT` with no body. `presence::force_availability(None)` now sends exactly that, and a unit test covers the request body (`force_body`). Callers are unchanged (avatar menu, tray, `probe presence reset`).
- **Not verified live:** Boss had set Appear offline himself, so no presence change was sent. Next time Boss's status is forced, check with `probe presence reset` and then `probe presence`.
- Seen but not changed: the bundle sends Appear offline as `{"availability":"Offline","activity":"OffWork"}`. We send it without the activity. This is noted in `docs/protocol.md`.

## 2026-11-05: renamed to Parley (app, bundle, Keychain, folders, env vars)

**What:** the in-repo part of `docs/rename-parley.md`. Package and binary `parley`; bundle `target/<profile>/Parley.app` (name Parley, executable `parley`, id `rs.parley.app`, usage strings name Parley); `APP_NAME = "Parley"` (app menu, tray, Quit/Open Parley, notifications, welcome and splash with "Invoke the right of parley."); a new **About Parley** item in the app menu (version, tagline, Microsoft disclaimer, native alert); README.md with the name, tagline and long description. Sent to Microsoft: User-Agent `parley/<ver>`, DTLS cert CN `parley`. Unchanged on purpose: the dev meeting topic "msteams-rework dev meeting" (the app and probe find the existing meeting by it) and the probe's Meet now title; the `teams-*` crates; the repo folder and Orca workspace. Env vars `MSTEAMS_DEBUG_*` → `PARLEY_DEBUG_*`, `MSTEAMS_DEV_MEETING` → `PARLEY_DEV_MEETING` (code, docs, the snapshot above and every worker spec; history entries below keep the old names).

**Migration** (`teams_core::migrate`, run first thing by the app and the probe; one `/usr/bin/security` existence check per start once done):
- Keychain: `msteams-rework` → `parley` (release), `msteams-rework-dev` → `parley-dev` (debug). Existence is checked without reading the secret; only when the new item is missing and the old exists, it reads the old one, writes the new one, reads it back, and deletes the old one only then.
- `~/Library/Application Support/msteams-rework` → `…/Parley` with one `rename` (cache.sqlite with its WAL, so the settings, and dev-meeting.json). Every reader now goes through `teams_core::data_dir()` (store, dev meeting path, probe).
- `~/Library/Caches/msteams-rework` (avatars) is deleted; avatars now go to `~/Library/Caches/Parley/avatars`.
- If the new item or folder exists, nothing happens (an old one left next to it stays).
- `probe migrate --dry-run` shows what it would do; `PARLEY_DEBUG_MIGRATE_DRY=1` makes the app only log it (private instances).

**Verified:** decision unit tests (new present → nothing; old only → migrate; neither → fresh) and a folder move test; the ignored end-to-end test with throwaway Keychain items and temp folders, in debug (`security`) and release (`keyring`): dry run changes nothing, the run moves all three, the old items are gone, a second start does nothing. Dry run against Boss's real items (debug and release probe): would move both Keychain items, the folder and delete the avatar cache; nothing changed afterwards. Private debug instance under a throwaway HOME: "Welcome to Parley" and the About alert (screenshots). `cargo test --workspace` passes; release `Parley.app` built.
**Not verified:** the real migration (runs when Boss first starts Parley), and the release Keychain prompt itself.

**What Boss should expect at the first start of Parley.app** (quit msteams.app first):
- A Keychain prompt: "parley wants to use your confidential information stored in "msteams-rework"". Enter the login password and click Always Allow. Possibly a second one for deleting the old item. No new sign-in or MFA. As before, each release rebuild prompts again, now for the "parley" item.
- macOS treats it as a new app (`rs.parley.app`): notifications are asked again, and microphone, camera and Screen Recording are asked again on first use. Re-pin it to the Dock (and re-add to Login Items if it was there).
- Chats, settings and theme come back from the moved cache; avatars download again.

## 2026-11-05: honest RAM in the status bar (footprint, not RSS); memory after a call, round 2

**Why:** Boss's status bar showed RAM 269 MB (peak 284) after a call. Measured read-only at the same time: RSS 270 MB, phys_footprint 167 MB (73 MB IOSurface in 20 regions, 11 MB IOAccelerator). Idle footprint was about 121 MB in the previous round.

**Code:**
- `stats`: the status bar's RAM and peak are now `phys_footprint` (`proc_pid_rusage` `RUSAGE_INFO_V2`, one syscall per 2 s sample), the number Activity Monitor's "Memory" column shows. RSS also counts the shared framework pages a call maps in (VideoToolbox, AVFoundation, CoreAudio, Metal), which stay resident. macOS only (`libc` is now a macOS dependency of `app`). Other platforms keep sysinfo's RSS; on Linux, PSS or RssAnon from `/proc/self/smaps_rollup` would be the honest number (M14). Test `footprint_counts_dirty_memory`: writing 64 MB raises the footprint by at least 60 MB.
- Dev aid `MSTEAMS_DEBUG_OPEN=call:dev:<n>` (n ≤ 5): n dev-meeting calls in one process, each after 90 s idle, each left after 60 s. `call:dev` is unchanged.

**Measured** (private debug instance, window 2560×1682 px, dev meeting, alone: synthetic camera on in the app, and the probe sharing the synthetic window from a second endpoint of ours, `probe call meetnow 45 --share synthetic`; all 3 + 3 calls left cleanly; `footprint -v`, `vmmap`, `heap`):

| | footprint | RSS | IOSurface regions |
|---|---|---|---|
| idle before the first call (settled, 50–90 s) | 90–93 MB | 163 MB | 2 drawables dirty + 1 clean |
| during (camera + received share), calls 1/2/3 | 126 / 123 / 122 MB | 178–180 MB | 22 |
| 25 s after leave, calls 1/2/3 | 117 / 114 / 113 MB | 176–178 MB | 18 |

- **No per-call growth:** after-leave footprint 117 → 114 → 113 MB and 18 IOSurface regions after each call. The leftover self-view surfaces get new IDs each call, so they are replaced, not piling up.
- **What stays after leave (+20–24 MB), all inside gpui's Metal renderer (`gpui-pre-apple` 0.3.10), not our media code:**
  1. The window's third `CAMetalLayer` drawable (`maximumDrawableCount` 3; 2560×1682 BGRA = 16.8 MB here). Before the call it was clean (purgeable). The call's 30 fps redraws make it dirty, and it stays dirty.
  2. The last three self-preview IOSurfaces (1280×720 `420f`, 4 MB; about 9 MB with a real 1080p camera), held only by gpui's `CVMetalTextureCache`, which gpui never flushes (`CVMetalTextureCacheFlush`). `heap` after leave: 3 `CVPixelBufferBacking`, 0 `CVPixelBuffer`, 0 `CVMetalTexture`. Our pools, the capture and the VideoToolbox sessions are gone. The received share's buffers are freed: the camera kept drawing after the share ended, and that ages them out of the cache.
  3. About 3 MB of Malloc Small.
- **Cross-check:** in one run the private window was occluded (not drawn), so the stage never subscribed to the share. With no drawing, the footprint went straight back to idle after leave (90 → 88–99 MB, 0 CoreVideo surfaces). The leftovers come from drawing, not from teardown.
- **Boss's 73 MB of IOSurface** fits three drawables at his window size (a large Retina window is about 20–24 MB each) plus the preview surfaces of a 1080p camera. That is normal for the window, not a leak.
- **Decision (Boss, option C):** gpui is not patched or vendored. Known upstream item: `MetalRenderer::draw` should call `CVMetalTextureCacheFlush` (frees item 2), and could drop to 2 drawables when idle (item 1). Both are in `gpui-pre-apple`'s `metal_renderer.rs`.

**Not verified:** a release build and Boss's real camera (the numbers above are debug + synthetic camera, with the join backtrace switched off locally for the measurement). The gpui flush fix was not measured: a patched build was made out of tree, then dropped after the decision. This Mac lost Xcode's Metal toolchain (`xcodebuild -showComponent MetalToolchain`: uninstalled), so a fresh `target/` can't compile gpui's shaders; this worktree built from an APFS clone of `dev`'s `target/debug`. `cargo test --workspace` and `cargo build -p msteams` pass with no new warnings.

## 2026-11-04: video CPU (no polling in the media loop, one redraw tick), moving shares 10/10, camera bitrate ladder

**What** (branch `videoperf`, details and tables in `docs/calling.md` §19):
- **Profile** (release with symbols, private instance, dev meeting, synthetic camera both ways): capture → scale → encode and decode are already zero-copy and in hardware (VideoToolbox scales on the hardware scaler and encodes out of process; the self-preview mirror is ~0.1 %). The avoidable cost was wakeups: the media loop woke every 5 ms while sending video and called `setsockopt` on every turn; decoded frames and the self-preview redrew the window independently; the synthetic camera made an IOSurface per frame.
- **Fixes:** non-blocking media socket + `poll(2)`, encoders wake the loop with an empty datagram (`share::FrameTx`), `Stats::wakeups`; the stage redraws on one 33 ms tick; synthetic camera from a pool.
- **Moving shares:** nothing is sent on mid 11 before the MP's first request (like the web client, whose share encoding stays inactive), the stream starts with a keyframe, and `max-br` is used in full (was half). `vdclc` is in our `syn` and handled (the MP still used HTTP). New `probe call meetnow --share synthetic` (moving 1640×1080 texture, no display needed).
- **Camera:** bitrate also capped by the web client's ladder for the encoded size (`camera::bitrate_ceiling`, 720p 2.5 Mbit/s … 180p 175 kbit/s), ceiling 2 → 2.5 Mbit/s; the rest already matched (Constrained Baseline 42C02A, real-time, no reordering, keyframes on request only, `max-fps`).

**Verified live** (dev meeting, our endpoints only, calls ≤ 90 s, all left):
- Moving share forwarded in **10 of 10 runs** (295–582 frames of 1640×1080 decoded per run, 0 lost; the MP ramped `max-br` to 3081–3236; 1.5–2.2 Mbit/s). Run 1 with the SCK test window, runs 2–10 with the synthetic share (the screen was locked).
- CPU, before → after, same scenario: instructions retired 209 → 160 M/s (−23 %), wakeups ~372 → ~308 /s, billed energy ~10 → ~6.2 mW, media-thread busy samples −40 to −47 %. Whole-process % of a core: 17–21 % → 13–21 % (display awake, 3 runs each), 14.6–16.9 % → 14.0–15.2 % (display asleep). Audio-only: 7.8 → 8.1 %, 106 → 108 M instructions/s (no regression).

**Not verified / open:**
- **Why** the MP held moving shares back is not proven: a control with the old sending (pre-request ≤ 150 kbit/s, half `max-br`) and the synthetic source was forwarded 6 of 6 tonight too (with 3–5× fewer frames). The old-vs-new comparison with the SCK moving window needs an unlocked screen.
- The < 15 % target is met only in quiet runs; the Mac was loaded (load average 5–17) and the time-based CPU numbers spread ±4 points. No comparison with the official client in the same call (Boss away; earlier measurement 50 %+).
- `vdclc` over MCP is unit-tested only; `ssbwe` is not sent; Opus encoding (~2 % of a core even when muted) left for after the echo-cancellation work.
- Around 22:00 coreaudiod stopped answering new clients (any VideoToolbox encoder creation hung in the HAL); Boss restarted it. Cause unknown (several agents were opening audio devices).

## 2026-11-04: echo cancellation and noise suppression (opt-in), paused before the call tests

**What** (branch `echo`, details in `docs/calling.md` §14):
- Settings → Devices: **Echo cancellation** ("Lets you use speakers without the others hearing an echo.") and **Noise suppression** ("Reduces background noise from your microphone."), both off by default and saved like the devices. A switch flipped during a call applies to it at once (`CallCmd::Processing` → `Running::set_processing`).
- Echo cancellation: macOS Voice Processing IO (`teams-media/src/vpio.rs`), with mic and speaker in one unit, the saved devices set by UID, and ducking of other apps set to its minimum. It is used only with the mic and never on official Teams' virtual device. When it is off, the cpal path is unchanged. The jitter buffer, clocking and Opus are unchanged in both modes.
- Noise suppression: RNNoise (`nnnoiseless`) on the mic frames, in both modes (VPIO's own noise suppression can't be switched on its own).
- `probe audio-bench` (no call: plays a tone or noise through the pipeline and prints the mic level), `--aec` / `--ns` for `probe call`, and the mic's mean level in the probe's media line.

**Verified** (bench only, built-in speakers at 25 %):
- Echo: tone -39 → -66 dBFS, noise -41 → -61 dBFS with echo cancellation.
- Live switch: works in both directions, with a gap of about 1 s.
- CPU (% of one core): plain 4.6, with noise suppression 6.2, with echo cancellation 18.4, with both 20.
- Ducking with the `Min` setting: -16 dB on other audio (the default is -60 dB). It can't be turned off.
- Unit tests: settings default and round trip, path selection (including the Teams device), live processing, RNNoise on fan-like noise.

**Incident:** VPIO opened repeatedly on the "Microsoft Teams Audio" loopback device (during the ducking test) left coreaudiod not answering new clients. Boss has to run `sudo killall coreaudiod`. That device is now excluded from VPIO and from the bench. I also kept playing test noise for about 10 minutes after Boss's pause message, because I hadn't checked the mailbox. I check it before every sound from now on.

**Not done:** the echo bot call with and without echo cancellation, an external noise test in a call, and CPU in a real call. These wait for the coordinator's "resume", then Boss's by-ear check. A VPIO open blocks the media thread for about 1–1.5 s on a live switch. Bluetooth and USB devices with VPIO are untested.

## 2026-11-04: menu bar (tray) icon: Open, status, unread, Leave call, Quit; Dock click reopens the window

**What** (branch `tray`):
- **`app/src/tray.rs`:** an `NSStatusItem` made directly with objc2 (no `tray-icon` crate: gpui owns the run loop, and AppKit menus need nothing more). Created once in `main` (`tray::init`), kept as a gpui global, so reopening the window never adds a second icon; it goes away with the process. Menu clicks go from an objc2 target class (`trayItemClicked:`, the item's tag) through a channel to a gpui task that runs the command with `&mut App`.
- **Menu:** Open msteams; the current status as a submenu title with Available, Busy, Do not disturb, Be right back, Away, Appear offline (`presence::SELECTABLE`, current one checked, same `Shell::set_status` as the avatar menu); "N unread" (same count as the dock badge, now `Shell::unread_count`); "In a call" + Leave call (`CallView::leave`) during a call; Quit msteams (`cx.quit()`, whose hook leaves a call first). Names use `APP_NAME`.
- **State:** `tray::attach` observes the main window's `Shell` (`tray_state`: status, unread, in call) and rebuilds the menu only when that changes. Closing the window drops the `Shell` (and its session), so the menu falls back to Open and Quit until the window is back.
- **Open / Dock:** `main::show_main_window` activates the app and fronts the window, or opens a new one (new `Shell`, session restored from the Keychain). It also handles `on_reopen` (Dock icon clicked with no window open).
- **Icon:** `app/assets/tray-icon.svg`, an 18 × 18 pt template SVG (placeholder: a speech bubble outline). With unread chats a dot is drawn top-right, cut out of the artwork (`with_dot`, works on any single `<svg>`). How to replace it: `docs/assets.md`.
- Unit tests (4): menu with no session, status submenu with the current status checked (BusyIdle → Busy), unread and call items and their commands, the dot SVG transform.

**Verified (private debug instance from the worktree, Boss's instance untouched):**
- The status item exists (AX `AXExtrasMenuBar` of our pid, 36 × 24 pt) and its menu read through AX: Open msteams, Available ▸ (✓Available …), 8 unread, Quit msteams. It doesn't show on Boss's screen: Thaw keeps new items in its hidden section, and its AX exposure came and went, so the rest went through `MSTEAMS_DEBUG_TRAY` (real `NSMenu.performActionForItemAtIndex` → target → channel → command).
- Status: Busy from the tray (once through AX, once scripted): `probe presence` read `Busy / Busy`; Available back: `Available / Available`; the submenu check moved with it.
- Close the window → 0 windows, menu = Open + Quit; Open msteams → 1 window with the full menu again. Close again, then a real reopen Apple event (`kAEReopenApplication`, what a Dock click sends) to our pid → 1 window.
- Echo test call (`MSTEAMS_DEBUG_OPEN=call:echo`, silence): menu showed In a call + Leave call; Leave call logged `call: left` and the items went away.
- Quit msteams: the process exited (so the icon is gone).
- The button rendered to PNG: the bubble outline with the unread dot, cut cleanly.
- `cargo test --workspace` and `cargo build -p msteams` pass with no new warnings.

**Not verified / found:**
- Seeing the icon on a menu bar by eye (hidden by Boss's Thaw) and a physical Dock click (the same Apple event was sent instead).
- **Pre-existing bug:** Reset status (`DELETE me/forceavailability/`) fails with HTTP 401 `{"substatuscode":{"value":40102}}`, from the app's avatar menu and from the probe alike; the HARs only have the `PUT`. So it isn't in the tray. After the test Boss's status was set back to Available with a `PUT`, which is a *forced* Available (no auto-Away) until the reset is fixed or Boss picks another status.

## 2026-11-04: apps and bots stay out of chat names

Installing Jira into a 1:1 adds a `28:` bot member, so untitled chats read "Jira, Jan Winter" with "JK"-style initials. `chat_name` (app/src/shell.rs) now leaves `28:` members out, unless only bots remain (Leapsome still reads "Leapsome"). New `one_on_one_partner` drives the row's partner (photo, presence, header status, notification titles, open-chat-with-person) and picture: a chat with one other person plus apps counts as 1:1 even when the server says it is a thread (`19:…@thread.v2` with Jan + Jira). Search, Activity and notifications take names from the chat rows, so they follow too. Unit test `bots_stay_out_of_chat_names_and_one_on_one`.

Verified: a private debug instance against Boss's live cache logged the rows (temporary log line, removed). The Jira chats read "Jan Winter" (both the 1:1 and the Jan+Jira thread) and "Karim Barth" with their partner set, and the Confluence Cloud ones read "Aicha Diarra" and "Mathias Monstrey". No messages sent, no chats opened or changed. Not checked: the full-size screenshot (the window came up too small to read).

## 2026-11-04: video polish: Teams grid and floating self view, cached call chrome, dominant-speaker rings, 1080p camera, share caps

**What** (branch `videopolish`, after Boss's live test; details in `docs/calling.md` §18):
- **Layout** (Boss's shot: two stacked full-width tiles over the call bar and under the status bar). The stage measures itself and places tiles absolutely: Teams' grid (2 side by side, 2 × 2, 3 × 3 …), 16:9, centred, clipped to the stage; window resizes re-lay it out. Our camera floats bottom-right (a fifth of the stage, 160–280 pt); alone we are the one tile; the share layout keeps the camera strip. `video_tile::{layout, gallery_rects, self_rect}`, unit-tested (inside the stage, no overlaps, 16:9, 1–12 tiles × 5 window shapes).
- **CPU:** in this gpui a notify re-renders the view and all its ancestors; only cached siblings are reused. New `VideoStage` view (frames, self view, size, subscriptions) is the only thing frames and preview frames notify; the top bar and participants list are cached `Part` views of `CallView` (same code), redrawn on call changes only.
- **Talking rings:** follow the MP's dominant speaker (MCP `dsh`, newest first) while that source is still in the audio CSRCs; CSRC-only without MCP. `speakers`, `mcp::take_dominant`, unit-tested.
- **Camera (helper):** best capture format up to 1080p30 (`420f`), full-size mirrored IOSurface self view drawn with `surface()` (was 320×180 BGRA stretched ~4×), encode/request logging. Profile stays Constrained Baseline (the MP answers `42C02A`).
- **Moving shares (helper):** the MP's `controlVideoStreaming` for our share went to the camera; requests are now routed by `sourceId`, the share starts ≤ 150 kbit/s, runs at half of `max-br`, re-forces dropped keyframes.
- Dev aids: `MSTEAMS_DEBUG_CAMERA_ON=1` (camera on at connect), `MSTEAMS_DEBUG_CALL_AUDIO=silence`.

**Verified live** (dev meeting, our endpoints only, every call < 2 min and left; screenshots in the session scratchpad):
- App (debug): 1 remote camera = one big tile + our floating mirrored camera; 2 remotes side by side; a remote share on the stage with the strip and our camera at its corner; the top bar and status bar never covered.
- Rings: app tone + silent probes → `dsh` `[840,201]`, only our ring; app silent + probe tone → `dsh` `[1266,840]`, only the probe's tile and list entry ring.
- Camera (real FaceTime HD, helper): captured 1920×1080 at 30 fps; viewer decoded 1280×720 at ~27–29 fps, 0 lost; the MP ramped `max-br` to 1482 and we encoded up to 2 Mbit/s. Remote sharpness (mean |Laplacian|) the same before and after on a plain scene; the self view is clearly sharper.
- Moving share: came through at ~1.9 Mbit/s (1640×1080, ~10 fps, 0 lost, B's `bwe` 0.6 → 12.5 Mbit/s) in **3 of ~11 runs** only.

**Measured CPU (release, 1 remote synthetic camera + our synthetic camera):** first HEAD run 20.2 % of a core (main thread 446/2294 busy samples, `Window::draw` 336); back to back later under the same load HEAD 29.6 % (`Window::draw` 61) vs this branch 31.2 % (`Window::draw` 39–51) while decoding 1280×720 instead of 960×540. The window's drawing is now ~2 % of a core; the media thread (~10–12 %) and the display link dominate. The totals are noisy (other builds and agents ran) and the first run's heavy redraw did not reproduce, so the gain is shown by the profile, not by the total.

**Not done / open:** why the MP forwards a moving share only sometimes (one request without `ssrc` then silence; ideas: `vdclc` in our `syn`, `ssbwe`, a smaller share); High profile (not negotiated); two real talkers and DTX'd clients for the rings; the official client as viewer (Boss's own devices don't see each other's cameras). Leftover: `target/before/` (5 GB build cache from the helper) can be deleted.

## 2026-11-04: camera out: our webcam on mid 1, Camera button, self-preview

**What:** our camera in calls (branch `camout`). Signaling as captured (applyChannelParameters `maxVideoSendCapabilities` + updateMediaDescriptions mid 1 `sendrecv`/`main-video`, tag `v_N`; off = mid 1 `recvonly`); AVFoundation capture (NV12 720p, device from Settings → Devices → Camera) or `MSTEAMS_DEBUG_CAMERA=synthetic` (colour bars + moving box); VideoToolbox H.264 with the share's settings; one RTP clock for mid 1 per call; the call bar's Camera button (joins off) and a mirrored self-preview in our tile from the captured frames. Code: `teams-media` `camera.rs`, `webcam.rs`; `calling::Call::start_camera/stop_camera`, `control_video_streaming`; `app/src/self_view.rs`; `probe call meetnow --camera N`. Details: `docs/calling.md` §17, `docs/protocol.md`.

**Found (the reason nobody saw our camera at first):** the MP forwards a camera only after a viewer subscribes, and then tells the sender what to send over the `call/controlVideoStreaming` callback (`max-fs`, `max-fps`, `max-br`, `rid=1`, `KeyFrame`). Frames bigger than `max-fs` are dropped, and mid 1's layers are matched by RID, so we send RID "1" and encode only after a request, at the requested size (360p for two tiles, 180p in a strip, 720p for one big tile), like the web client, which encodes 0 frames while alone.

**Verified live (dev meeting, synthetic camera, every call under 2 min and left):**
- Roster: our `video` stream (sourceId 202/415) flips `sendrecv` ↔ `recvonly` with each toggle; 3 on → off cycles in one call (probe), all requests 200/202.
- Joint runs with videoin: its probe decoded our camera 640×360 then 1280×720, 775 frames in 40 s, 0 lost; its app showed our tile (strip 320×180, gallery 640×360). Requests followed live (240 → 920 → 3600 macroblocks); 5 PLI/FIR answered with keyframes.
- MP RR before the RID change: highest sequence number followed our stream across 3 camera-ons, 0 lost. After it the MP sends no RR for our camera SSRC (it doesn't know that SSRC from the offer, like the browser's), so delivery is checked on the viewer.
- App (debug, private instance, synthetic): Camera button on → our tile shows the mirrored bars (`target/tmp/shots/camera-on2.png`); leave/SIGTERM went through the existing teardown (`call: left`).
- Real webcam (Boss's go-ahead): the app opened "FaceTime HD Camera" for 9 s and turned it off again, then left. No prompt (access already granted) and no viewer, so nothing was encoded. **Not verified:** the real-camera preview picture, and that the green light goes out (the code stops the session synchronously); Boss to check.

**Measured:** release probe, 720p synthetic camera on ~66 of 100 s (before request gating, so encoding all the time): 5.6 s user + 4.6 s sys over 112 s = **9 % of one core** for the whole process (12–15 % in `ps` while the camera is on), 52 MB max RSS. Debug app with the synthetic camera at 360p: 26 % CPU and 278 MB by its own resource bar (265 MB before camera-on). The synthetic generator is part of that; a real camera's capture runs in the system.

**Merged with dev (video in), re-verified:** our app (synthetic camera, data channel now open) + our `probe --watch` as the viewer: the requests still come over the HTTP callback, and the viewer decoded 1280×720 at about 27 fps, 898 frames, 0 lost; the app's tile shows the mirrored self-preview (`target/tmp/shots/merged-camera-on.png`). The `sequence-number` now uses `teams_core::video::next_sequence`. Seen there, not ours: with two tiles in a 1280×873 window the video-in gallery overflows the stage (the top tile covers the call bar, the bottom one runs under the resource bar).

**Not done / open:** one layer only (no simulcast); requests over MCP `vdclc` (not in our `syn`); presence while on camera. Release builds read the real Keychain, so a rebuilt release probe waits on a Keychain prompt; use the debug probe for live runs.
## 2026-11-04: video in: other participants' cameras and screen shares in the call screen
What: we now receive, decode and show remote cameras and screen shares (docs/calling.md §16).
- **Protocol (bundle + live):** the MP sends a source only after a **source request**. The web client sends it as MCP `sr` on the SCTP data channel; the HTTP forms (`applyChannelParameters`, legacy `controlVideoStreaming`) answer 2xx but nothing comes. We open the in-band channel `main-channel` (str0m SCTP client), `syn` → the MP's `ack` → `sr` per receive line (`sourceId` from the roster, `streamMsid` = our line's `x-source-streamid`, size in macroblocks) → `sr_res ok`; heartbeats; the HTTP form stays as a fallback when the handshake fails. Cameras take the first free line of mids 2–10, a share goes on mid 11; `sourceId -1` stops a line.
- **Surprises found live:** the MP sends with **our offer's PTs** (H.264 102 / RTX 103, not its answer's 107/99; str0m dropped them until registered); video CSRC = the source's roster `sourceId`; the MP forwards only within its downlink budget (`bwe.video_bw`, 360 kbit/s at the start); our own other device's share is forwarded (the web client shows it too).
- **Media:** `depacketize` (RFC 6184 single NAL/STAP-A/FU-A, reordering, 150 ms wait for a NACK repair, then drop + PLI + wait for an IDR), `decode` (VideoToolbox, one session per line, re-made on new SPS/PPS = resolution change; output IOSurface full-range NV12 that gpui's `surface()` draws with no copy), `video` (one decode thread, a 4-deep queue that resets to a keyframe when full, latest frame per line, at most one UI wake per frame, hidden lines not decoded), `speakers` (talking rings from the audio CSRCs), transport-cc feedback on.
- **UI** (`app/src/video_tile.rs`, `call.rs`): a gallery of 16:9 tiles (camera or avatar, name, mute, talking ring); someone sharing → the share on the stage fitted to its aspect ratio + a camera strip; subscriptions follow the layout (sizes by tile count and height, like the web client); our other devices get their own tile; the minimized call screen decodes nothing.
- **Probe:** `probe call meetnow --watch` (subscribe to every other endpoint, decode counters, `PROBE_VIDEO_DUMP=<dir>` saves the last frame as PGM).

Verified live (dev meeting; only our own endpoints and camout's, each call under 2 min, always left):
- Remote share (our probe A → probe B): 1640×1080 decoded, correct picture. Remote camera (camout's synthetic camera → probe B): 640×360 then 1280×720 mid-stream, ~19–20 fps, 0 loss; camera off → unsubscribed. App: share on stage + camera strip, then gallery with the camera tile (screenshots in the session scratchpad, not in the repo).
- CPU/RAM: probe B (debug build) with one 720p camera: 7.8 % of a core, 39 MB RSS. The app (debug) with a 1080p share + a 180p camera: 30–58 % of a core, ~275 MB RSS.

Not verified / gaps:
- **App CPU:** every decoded frame re-renders the whole window, including the chat list and conversation under the call screen (the shell draws them under the call overlay). Proposed fix: render only the call screen while it is visible (shell.rs); not done. A release build was not measured (a rebuilt release binary waits on a Keychain prompt).
- A moving share at 1–2 Mbit/s was not forwarded in a 20 s call (the MP's downlink budget starts at 360 kbit/s); whether it ramps up with time and our TWCC feedback is open.
- Talking rings ring on every tile with our test endpoints (they send continuous tone/silence, which the MP lists as CSRCs); real clients with DTX are expected to ring only while talking. Not verified.
- The official client as the remote (Boss's check from another device); real packet loss (unit-tested only); more than one camera at once; colour: gpui's NV12 shader uses BT.601, senders BT.709 (slight hue shift).
- Merge with camout: `teams_core::video::next_sequence` should also number camout's `maxVideoSendCapabilities`; both touch `Media::start`, the RtpPacket branch and `MediaEvent`.

## 2026-11-04: macOS menu bar with Quit (⌘Q); Quit leaves a running call first

Before this, the app had no menus, so the only way to quit was the Dock's right-click menu.
- **Menu (`app/src/main.rs` `app_menu`):** one application menu named after `APP_NAME` (one constant, also passed to `set_app_identity`; change it there for the Parley rename). Items: Hide msteams (⌘H), Hide Others (⌥⌘H), Show All, a separator, Quit msteams (⌘Q). Each one is a gpui action with a key binding, and `set_menus` shows the binding as the menu shortcut. Quit calls `cx.quit()`. Closing the window still keeps the app running, unchanged.
- **Quit during a call:** `cx.quit()` runs the existing quit hook (`Shell::watch_window` → `CallHandle::leave_blocking`). It sends the same `Leave` as the call screen and the SIGTERM path, and `run_call` does the usual teardown (hangup, then media stops). The wait is bounded by the new `LEAVE_TIMEOUT` (3 s, the value used before). Unit tests: `leave_blocking_returns_once_the_call_is_left` and `leave_blocking_gives_up_after_the_timeout`.
- **No Edit menu:** none is needed. Text inputs bind ⌘C/⌘X/⌘V/⌘A themselves (gpui-base `input/base/state.rs` key bindings), and gpui handles key equivalents without a menu. This was checked in the code, not with a live clipboard test.
- **Verified (private release bundle run from the worktree binary, Boss's instance untouched):**
  - Through System Events: the menu bar shows "msteams" with the five items, with ⌘H, ⌥⌘H and ⌘Q as shortcuts.
  - Clicking the red close button left the process running with 0 windows. Clicking Quit msteams then ended it.
  - ⌘Q, sent through gpui with `MSTEAMS_DEBUG_CLICKS="wait:3;key:cmd-q"`, quit the app.
  - Dev meeting (`MSTEAMS_DEBUG_OPEN=call:dev`, tone audio, alone, about 40 s): clicking Quit msteams logged `call: left` (the leave request succeeded) and the process exited within about a second.
  - `cargo test --workspace` and `cargo build -p msteams` pass with no new warnings.
- **Not verified:** a physical ⌘Q keypress (it was sent through gpui's dispatch, and the menu shortcut was checked through AX). It was not checked from the official client's side that we left the roster, though `call: left` means the server accepted the leave. Other "msteams" strings in the UI (the sidebar title, the Welcome screen, the notification title) still use literals and are left for the rename.

## 2026-11-04: fix: a second screen share in the same call showed no picture

Boss: share, Stop sharing, share again. We showed "You're sharing", but the official client showed a spinner, then a dark stage. Details: docs/calling.md §15 "Signaling", item 4.
- **Cause:** each share restarted mid 11's RTP sequence number and timestamp at random on the same SSRC and SRTP context. Whenever the new number fell behind the last share's, the MP dropped the whole share (its RR kept the old highest sequence number and it sent no PLI). The bug predates the callmem change and hit about half of the re-shares. Reproduced live with the probe: share 2 restarted at seq ≈10094 after share 1 ended at 33465, and the RR stayed at 33465 throughout; share 3 landed ahead by luck and worked.
- **Fix (`teams-media`):** `share::RtpClock` lives for the whole call on the media thread, so every share continues the sequence numbers (extended, so the SRTP rollover counter follows) and the 90 kHz timestamps. `Sharing` no longer has its own. Unit test `every_share_continues_the_rtp_numbering` (rollover, an 8 s pause, no step back). The signaling (`sequenceNumber` 1, `ss_<N>`) was already right and is unchanged.
- **Diagnostics:** `ShareStats` gains `remote_seq` (the MP's RR highest sequence number) and `last_seq`; the probe prints `RR yes (seq <remote> of <ours>)`. `probe call meetnow <secs> --share <title> --shares N`: N stop→start cycles, with an 8 s pause after each.
- **Verified (probe, dev meeting, alone, synthetic window only, after the fix):** 3 shares in one call, each with RR tracking our sequence numbers (2187→3228, 3330→3725, 3920→4376), 0 lost, and NACKs answered on shares 2 and 3. All signaling calls returned ok. `cargo test --workspace` and `cargo build -p msteams` pass with no new warnings.
- **Not verified:** the app itself was not run (it uses the same `Running::start_share`/`stop_share` and `Call` code as the probe). The picture on the official client is still to be checked by Boss: share → stop → share → stop → share from the app. The "sharing" state is unchanged: it shows once the signaling succeeds, not once the MP reports packets, and stopping still tears down the capture, mid 11 and the UI.

## 2026-11-04: memory after a call: share picker thumbnails leaked GPU memory (fixed); no per-call growth

**Why:** Boss saw 288 MB during a call with sharing and 271 MB after leaving (120–160 MB idle before).

**Measured** (private debug instances at opt-level 3, dev meeting, alone; `footprint`, `vmmap --summary`, `leaks`, `heap`, `malloc_history`; scripts and logs in `target/tmp/callmem/`):
- Boss's instance after its call: footprint 240 MB, of which **153 MB `IOAccelerator (graphics)`** (gpui's GPU atlas), 50 MB IOSurface (window drawables), only 13 MB dirty malloc. The other running instance, with no call: 27 MB IOAccelerator.
- **Cause, ours:** the share picker's thumbnails are raw `Arc<RenderImage>`s. gpui keeps those in the window's sprite atlas until `drop_image` is called (only its image cache does that). Every picker opening added **about 8.5 MB** of atlas textures that stayed for the life of the process: 5 open/cancel rounds in one call, IOAccelerator 10 → 51 MB, still 49–51 MB after Leave. With the fix: 10 → 18 → 10 MB on each opening and close, 8–10 MB after Leave.
- **Leak check:** `leaks --atExit` on a probe call with 35 s of sharing: **0 leaks** (str0m, sockets, SCK, VideoToolbox, opus, cpal, jitter buffers, calling Trouter). `leaks` on the app after 2 calls: 3 leaks, 656 bytes (AppKit objects).
- **5 cycles in one app process** (join → Share → the test window → 20 s → Stop sharing → Leave, each about 51 s, all left; `MSTEAMS_DEBUG_CLICKS`): footprint after each Leave **129, 131, 133, 128, 130 MB**, RSS 201–207 MB: flat, no per-call growth.
- **Release-like numbers** (2 more cycles with the debug-only join backtrace switched off locally, not committed; a real release build would ask Boss for Keychain access): idle **121 MB footprint / 140 MB RSS**, peak while sharing **133 / 167**, after Leave **119 / 155**. Footprint returns to idle. The RSS that stays is clean, shared framework pages (CoreAudio, VideoToolbox, ScreenCaptureKit; `vmmap` "mapped file" resident 14 → 47 MB in debug), which the system reclaims when it needs to. It is not ours to free. **Footprint is the honest number** (Activity Monitor's "Memory"). Our status bar shows RSS.
- **Debug builds only:** the join's backtrace log (`join_dev_meeting`, `cfg(debug_assertions)`) makes std parse and cache the binary's DWARF: about 22 MB of heap and 450 MB of mostly clean virtual memory after the first join. Not in release; left as is.
- **Allocator retention:** after a call, Malloc Small is a few MB above the live heap. `malloc_zone_pressure_relief(NULL, 0)` 5 s after the call freed **0 bytes** and changed nothing (tried, not kept).

**Teardown checked in code:** `run_call` leaves, stops the media thread (`Running::stop` joins it; `Media`, the `Rtc` and the UDP socket drop with the thread; `Pipeline` with the cpal streams and opus state drops there too), aborts the calling Trouter task and unregisters. `Capture::drop` stops the tick thread, stops SCK, removes the output, drops the last frame, and completes and invalidates the VideoToolbox session. `CallView` drops the picker and the outline window on Leave/Ended, and the shell drops the `CallView` on `CallClosed`. The picker thumbnails were the only thing left behind.

**Code:**
- `share_picker`: the thumbnails are dropped from the GPU atlas when the picker is released (`cx.on_release` → `cx.drop_image`). Dev aid `MSTEAMS_DEBUG_SHARE_ONLY=<title>`: the picker lists only that source (the synthetic test window), so scripted clicks cannot pick anything else.
- `call`: **debug builds crashed the moment sharing started** (gpui's `debug_assert` "hover style already set": the red Stop sharing button added its own hover on top of `bar_button`'s). It now builds on `bar_button_unhovered`. Release builds were not affected (the last hover wins). The one crashed run could not send its leave; the server drops such an endpoint once media stops.
- Test `thumbnails_leave_the_atlas_with_the_picker` (gpui `TestAppContext`): the thumbnail is in the atlas while the picker is shown and gone after it closes; it fails without the release hook. `cargo test --workspace`: 147 pass; `cargo build -p msteams`: no new warnings.

**Not verified / open:** a real release build (Keychain prompt). In the first 5-cycle run, the 4th join stalled the UI for about 80 s and the process then stayed at about 59 % CPU redrawing the chat. That call ran 2 min, the only one over a minute. The cause is unknown (possibly App Nap or an occluded window); it did not happen again in the next 10 cycles. 25 joins of the dev meeting in total for this task (24 app, 1 probe), all alone. All were left except the crashed one, three of them by SIGTERM.

## 2026-11-04: fix: the meeting chat Join did nothing (join guard lost its hover state)

**Why:** Boss clicked Join in the dev meeting chat (release app) and nothing happened.

**Cause:** the join guard (`call::join_activation`, previous entry) reads "pointer over the button" from a `Rc<Cell<bool>>` made in `render`. gpui keeps its own hover state per element and calls `on_hover` only when that changes, so after any frame between the pointer arriving and the click (the status bar's CPU line every 2 s, presence, typing) the new `Cell` stayed `false` and the click was refused (`call: meeting chat Join ignored: …`). The Calendar Join had the same pattern.

**Code:**
- `ConversationView::join_hovered` and `CalendarView::join_hovered`: the hover state lives in the view, set by the button's `on_hover` listener and read by its `on_click`. The guard is unchanged: a press with no pointer over the button (gpui's accessibility press) is still refused, Enter/Space still accepted. No other button uses the guard (Leave and Share don't have one).
- Test `join_click_survives_a_rerender` (gpui `TestAppContext`, so `app` gets `gpui` with `test-support` as a dev-dependency, which adds test-only crates to `Cargo.lock`): accessibility-style press refused; pointer move → forced frame → click accepted; the old per-render `Cell` pattern refuses that click (the bug). `cargo test --workspace`: 146 pass; `cargo build -p msteams`: no new warnings.

**Verified (private debug instances, `target/tmp/joinfix/`):** `MSTEAMS_DEBUG_CLICKS="wait:8;move:1225,80;wait:5;press:1225,80"` on the dev meeting chat, with joining stubbed (temporary edit, not committed): the old code logs `Join ignored`, the fix logs `join requested by meeting chat Join, mouse click`; a `press:` alone on the fix is still `Join ignored`. **One live join** (the fix, no stub): call screen, alone in the roster (`live-call.png`), left on SIGTERM after about 12 s (`call: left`).
**Not verified:** the Calendar Join (the dev meeting isn't a calendar event; same change); Boss's release log (the app logs only to stderr). **Known gap, unchanged:** gpui's accessibility press moves gpui's idea of the pointer to the button's centre, so the next frame marks the button hovered and a second accessibility press after that frame would pass the guard (old code too).

## 2026-11-04: M12 follow-up: screenshare colours, text sharpness, resolution/frame-rate settings

Boss saw our share from official Teams and his phone: "text a little bit blurry, colours a bit faded". Then (added scope) Boss asked for optional Resolution and Frame rate settings up to 4K and 60 fps. Details and numbers: docs/calling.md §15 "Picture quality" and "Settings → Screen sharing".

**Code:**
- `screen`: SCK outputs **sRGB with the BT.709 matrix** (it gave the display's Display P3 before), and VideoToolbox writes BT.709 primaries/transfer/matrix into the SPS VUI. **Quality refresh:** once changed content has been still for 700 ms, or the bitrate has grown by half since the last keyframe, the last frame is re-encoded as a keyframe at the current bitrate (policy `share::refresh_due`, at most 20 % of the bitrate spent on such keyframes). `CaptureStats`/`ShareStats` count `refreshes`.
- Probe: `share-bench … [--ramp] [--dump out.h264]` (start at the call's start target for 3 s; write Annex B for ffmpeg); the live share stats show `refresh N`. `tools/share-test-window.swift --large`: a borderless 2560×1440 pt window (a 5K display's pixels) parked off-screen (40 pt corner at the bottom left of the main display), for offline checks that do not cover the screen.
- **Settings → Screen sharing:** Resolution (Auto / 1080p / 1440p / 4K-native) and Frame rate (Auto / 15 / 30 / 60), Teams-style dropdowns, saved in settings, used from the next call on (`Backend::start_call` takes the caps). Auto = 1080p, 30 fps, i.e. the policy above unchanged. `share::Quality`, `share::ceiling` (bitrate ceiling = 2.4 Mbit/s × pixels/1080p × fps/30, never below 2.4 Mbit/s; also the BWE maximum), `share::capped_fps` (the ladder relative to that ceiling, stretched to the cap). A red hint under the settings when they go past 1080p30. Probe: `--res 1080p|1440p|native --fps N` for `call meetnow --share` and `share-bench` (bench bitrate defaults to the ceiling). Screenshot (local, shows Boss's chat list): `target/tmp/sharequality-settings.png`; the section renders with Auto/Auto; the dropdowns and the hint were not clicked (that would change Boss's saved settings).
- 4 new unit tests (refresh policy, ceiling, capped fps, settings → caps incl. old saved settings). `cargo test --workspace`: 142 pass; `cargo build -p msteams`: no new warnings.

**Verified offline (decoding our own stream with ffmpeg):**
- Colours: sRGB colour bars decoded back within a few levels (green (102,251,65) → (0,255,1); summed error over 8 bars 505 → 54); range limited as before; `ffprobe`: bt709 everywhere.
- Text: a keyframe at the live start bitrate is 34.5–35.8 dB and stayed so on static content (repeats are skips); with the refresh it reaches 42.4 dB (= a fixed 2.4 Mbit/s encode, 43 dB) once the estimate is up. SCK's scaler equals ffmpeg area/lanczos.
- **Resolution kept at ≤ 1920×1080** (level 4.2, what the web client sends; the MP's answer even says 720p). 2560×1440 is visibly sharper for a 5K display but needs level 5.0 and no Teams client is known to send it: left as an option for Boss (see below).

**CPU/RAM, before → after** (release `probe share-bench`, synthetic 960×600 pt window → 1640×1080, 60 s of `top` 1 s samples after a 10 s settle, same Mac, M12 method; "before" = main at 61cd230):

| Content | CPU | top POWER | RAM | sent |
|---|---|---|---|---|
| static | 1.4 % → 2.0 % | 1.4 → 2.0 | 17 MB → 17 MB | 53 → 146 kbit/s (3 refreshes in 70 s, cursor moves counted as changes) |
| moving (60 Hz) | 5.6 % → 5.7 % | 5.6 → 5.7 | 17 MB → 17 MB | 2.3 Mbit/s, 28 fps (no refreshes) |

**Live (1 probe run in the dev meeting, alone, 65 s, left: leave ok, `end` code 0; no new meeting, nobody invited):** static synthetic window. The target started at 173 kbit/s (TWCC 204), climbed to 2.4 Mbit/s in about 25 s; **3 quality refreshes** came as it climbed (at ≈ 586 kbit/s, 1.6 Mbit/s, 2.4 Mbit/s); 5 PLI/FIR at the start as before, 0 NACK, RR 0 lost, RTT 12 ms; the roster showed us sharing.

**Settings scope, measured:**
- Offline (release `share-bench`, `--large --moving` 5K-pixel window, 60 s of `top`): 1080p30 4.5 % CPU (27 fps, 2.3 Mbit/s), **1440p60 5.6 %** (51 fps, 4.8 Mbit/s), **4K60 3.9 %** (43 fps, 7.3 Mbit/s; the window itself draws no faster), 4K60 static 0.4 %; RAM 12–18 MB. VideoToolbox encodes 4096×2304 at level 5.1.
- Live (3 more probe runs in the dev meeting, alone, 77 s each, each left: leave ok, `end` code 0; 4 live runs in total for this task): **the MP accepts >1080p and >2.4 Mbit/s** (no clamp, no rejection): 1440p60 twice, 4K60 once, the estimate climbed to 6.2 / 9.5 Mbit/s and the target to 5.3 / 8 Mbit/s, RR 0 lost, RTT 10–15 ms, 5 PLI/FIR at the start only, 0 NACK. Whole probe, `ps` CPU time over 40 s of sharing: **1440p60 12.6 % of a core, 63 MB RSS; 4K60 13.6 %, 59 MB** (M12 1080p live: 8.6–9.3 %, 23 MB).
- **Not verified:** >30 fps on the wire (the estimate stayed below the 60 fps rung, about 7.8 Mbit/s at 1440p60; 30 fps max live), and whether any receiver shows >1080p or >30 fps (no viewer; the answer's fmtp still says 720p/30 fps). Hence the hint, not a block.
**Not verified:** the picture on a receiver (no viewer in the runs): Boss's check below.

### Boss's by-eye check (pending)
1. Join the dev meeting ("msteams-rework dev meeting", join URL in `~/Library/Application Support/msteams-rework/dev-meeting.json`) from your phone and/or official Teams, camera and mic off.
2. Share from us: `swift tools/share-test-window.swift &` then `cargo run --release -p probe -- call meetnow 90 --share "msteams share test"`; or the app: `cargo build --release -p msteams` (bundle as usual) and `MSTEAMS_DEBUG_OPEN=call:dev ./target/release/msteams.app/Contents/MacOS/msteams`, Share → a window or your screen.
3. Expect: the colour bars saturated (pure yellow, cyan, green, magenta, red, blue; compare with the window itself), and text that sharpens visibly within about 10–25 s after the share starts (the refresh) and again about 1 s after scrolling stops.
4. Result here: colours ☐ OK ☐ still faded; text ☐ sharp enough ☐ still blurry.
5. Higher caps: the same with `--res 1440p --fps 60` (or Settings → Screen sharing → 1440p / 60 fps, then join): does the phone/Teams show the picture, sharper, smoother? Then `--res native`. Result: 1440p ☐ shown ☐ black/frozen; 4K ☐ shown ☐ black/frozen; 60 fps ☐ smoother ☐ no difference.

## 2026-11-04: Join from a meeting chat (in-app for the dev meeting), the dev meeting in the chat list

**Why:** Boss couldn't join the dev meeting from the app: Calendar Join only works for calendar events (a Meet now isn't one), and `MSTEAMS_DEBUG_OPEN=call:dev` is a dev aid that leaves after 60 s.

**Code:**
- `teams-core::csa::Chat.meeting_information.meeting_join_url` (CSA `meetingInformation`, in `docs/protocol.md`).
- `call::meeting_join` (pure): a `19:meeting_…` chat gets a Join; in the app only for the dev meeting (thread id from `dev_meeting_file()`), otherwise the browser with `meetingJoinUrl` (tooltip "In-app join for other meetings comes with video in"); no Join without a join link. `call::DEV_MEETING_TITLE`.
- Conversation header: Teams' purple **Join** with the camera icon on the right of meeting chats. No "meeting in progress" state: CSA has no field for it, so Join always shows.
- Chat list: while the dev meeting file exists and the meeting isn't in the CSA sidebar (a Meet now without messages isn't), a "msteams-rework dev meeting" row goes on top of Chats (also under the Meeting chats filter).
- Calendar: unchanged (in-app Join for the dev meeting was already there). Joining by click never auto-leaves; only the `call:dev` / `call:echo` env path does (unchanged).
- **Join safety** (the coordinator asked for it after the unexplained join below): every in-app join logs its source (`call: join requested by meeting chat Join, mouse click` / `calendar Join, …` / `MSTEAMS_DEBUG_OPEN=call:dev`) plus our own stack frames in debug builds. `call::join_activation` accepts a mouse click only with the pointer over the button (gpui hover state), or Enter/Space on the focused button. gpui delivers an accessibility press as a synthetic mouse down/up at the button's centre with no pointer move, so that press is refused and logged (`Join ignored`). Tradeoff: VoiceOver can't press Join for now.
- **Bug fixed:** the call screen overlay wasn't occluding, so clicks on it also reached the chat underneath. The live run showed it: the Leave click also pressed the meeting chat's Join, which sits at nearly the same spot. No second call started, because the call was still set at that moment. The overlay now uses `.occlude()`.
- `MSTEAMS_DEBUG_CLICKS` gained `press:x,y` (down and up with no pointer move, like an accessibility press).
- 3 new unit tests (meeting chat join URL parse, join decision, activation guard). `cargo test --workspace`: 141 pass; `cargo build -p msteams`: no new warnings.

**Verified (private instance, screenshots in `target/tmp/joinui/`; local only, the picker shows Boss's windows):**
- No call: the dev meeting row in the list (`list-1.png`); clicking it opens the chat with Join in the header (`stub-2.png`). Three repeats with joining stubbed made no join request. `press:` on Join logs `Join ignored` and doesn't join.
- **Live, 1 approved click test** (dev meeting, alone, 25 s, ended by our leave): click row → click Join → call screen, alone in the roster (`live-4.png`) → Share → "Share content" picker (`live-6.png`) → Escape → Leave → back in the chat, which shows "Meeting ended · 25s" (`live-9.png`). Log: one `join requested by meeting chat Join, mouse click`, one `call: left`. The extra join request from the Leave click-through is the bug above.
- **Unexplained join, before the guard:** in a setup run whose only scripted click was the dev meeting row, my instance ended up in the dev meeting (alone, under 30 s, left on SIGTERM: `call: left`). It didn't reproduce in 3 stubbed repeats, and I don't know the cause. The click-through bug can't explain it, because no call screen was up before. The log showed an accessibility client attached (`Accessibility activated`), so an external accessibility press on "Join" is possible; the new guard refuses that press, and the source log will show what triggered any future join.
- **Not verified:** the `.occlude()` fix live (it needs another call); Browser Join for other meetings (would open the browser; logic unit-tested only); the Calendar Join path (the dev meeting isn't a calendar event).

## 2026-11-04: dev meeting file restored to a stable location; no more accidental Meet now

**Why:** `target/tmp/m11-meeting.json` (the dev meeting's join info, gitignored) was lost with the worktrees, and a probe run without it would create another Meet now (one more chat in Boss's list).

**Code:**
- `teams-core::calling`: `dev_meeting_path()` (`MSTEAMS_DEV_MEETING`, else `~/Library/Application Support/msteams-rework/dev-meeting.json`, shared by every worktree), `dev_meeting_file()` (the same, or the old `target/tmp/m11-meeting.json` when only that exists), and the pure `find_meeting_threads` / `dev_meeting_from_thread`. `teams-core::chat`: `recent_conversations` and `thread` (read-only chatsvc GETs, in `docs/protocol.md`).
- Probe: `probe call dev-meeting-restore [--out <path>]` rebuilds the file read-only (the "msteams-rework dev meeting" meeting chat from the chatsvc conversation list, then `GET /v1/threads/<id>` → `{threadId, joinUrl}`; no meeting code or passcode exists for a Meet now). `probe call meetnow` refuses before connecting anything when there is no file, pointing to the restore, unless `--create-new` (replaces `PROBE_CREATE_DEV_MEETING=1`); `--print-only` shows which file and meeting it would join, without any network.
- App: `call::dev_meeting` reads `dev_meeting_file()`, so the dev meeting works without `MSTEAMS_DEV_MEETING` once the shared file exists (Calendar Join, `MSTEAMS_DEBUG_OPEN=call:dev`).
- 1 new unit test (conversation list match, thread → file). `cargo test --workspace`: 138 pass; `cargo build -p msteams`: no new warnings.

**Verified (read-only GETs only, no call):** the meeting chat is not in the CSA sidebar but is in the chatsvc conversation list (`threadType: meeting`, `isCreator: true`, one match); the restore wrote `~/Library/Application Support/msteams-rework/dev-meeting.json` with the same thread as M12's; `probe call meetnow --print-only` picks that file; with no file, `probe call meetnow 10` exits 1 with the restore hint and makes no request.
**Not verified:** a live rejoin from the new location (same content as the file M12 joined with, so expected to work); the app's Calendar Join with the shared file.

## 2026-11-04: M12 screen sharing out: the MP receives our stream; measured live

**Code:**
- `crates/teams-media`:
  - `screen` (macOS 14+): `sources()` (displays, then titled normal-layer windows, with app and pid), `thumbnails()` (SCScreenshotManager, BGRA), permission (`has_permission`, `request_permission`), and `Capture`: ScreenCaptureKit → GPU scale to fit 1920×1080, NV12 → VideoToolbox hardware H.264 Constrained Baseline, real time, low-latency rate control, no reordering, keyframes on request. Our own windows are excluded from display captures.
  - Frame changes: SCK marks unchanged display frames `idle`, but **window captures are `complete` and fully dirty on every frame even when nothing changes** (measured), so each frame is compared with the previous one (NV12 planes, row memcmp). Unchanged content is re-sent once a second; keyframe requests re-encode the last frame within 50 ms.
  - `share` (pure): bitrate = 85 % of min(TWCC, REMB) in 100 kbit/s – 2.4 Mbit/s; fps ladder 5–30 from the bitrate, capped at 15 for calm content (up to 30 only when frames change at the capture rate); keyframes at most every 500 ms (no PLI storm); `fit`, `frame_due`, `motion_cap`, `rows_equal`.
  - `h264` (pure): AVCC → NAL units → RTP payloads (single NAL / FU-A, mode 1). str0m keeps its packetizer private and we run it in RTP mode.
  - Media thread: mid 11 declared with our SSRC and RTX SSRC; H.264 PT 107 / RTX 99 (the MP's) registered in str0m's codec table and checked against the answer; BWE on (seed 600 kbit/s; desired 2.4 Mbit/s only while sharing); PLI/FIR, TWCC, REMB and mid 11 egress stats (RR, NACK, RTT) feed `ShareStats`. `Running::start_share/stop_share`, `MediaEvent::ShareStopped`.
- `teams-core::calling`: `screen_sharer_body`, `media_descriptions_body`, `Call::start_sharing/stop_sharing` (requestId continues from the offer, tag `<participantId>;ss_<N>`), `Endpoint::sharing` from the roster's `applicationsharing-video` stream; the offer's mid 11 carries `ssrc-group:FID`.
- App (by a helper worker, reviewed): **Share** button in the call bar (enabled once in the call), permission check with an explanation and an "Open System Settings" link when denied, a "Share content" picker with Screens and Windows grids and thumbnails (loaded off the UI thread, our own windows filtered out), a red "You're sharing <title>" bar with **Stop sharing** (the bar button turns red too), and a red 4 px click-through outline window around the shared display or window (follows a window every 250 ms). Backend: `CallHandle::share`, `CallUpdate::Sharing/ShareError`; a capture that ends by itself sends the stop. Dev aid: `MSTEAMS_DEBUG_SHARE_PICKER=1` opens the picker alone (screenshot `target/tmp/m12-picker.png`, local only: it shows Boss's windows).
- Probe: `probe call meetnow [secs] --share <display|title>` (shares from 3 s after acceptance, stops 5 s before leaving, logs our roster sharing state and share stats); `probe share-bench <display|title> [secs] [--bitrate bps]` (capture + encode + packetize, no network). The probe now leaves on SIGTERM as well as Ctrl-C, and **refuses to create a new Meet now** when `target/tmp/m11-meeting.json` is missing (`PROBE_CREATE_DEV_MEETING=1` to override).
- `tools/share-test-window.swift`: the synthetic window for automated runs ("msteams share test"; static pattern, `--moving` scrolls text and moves a bar at 60 Hz, App Nap disabled).
- 12 new unit tests (packetizer, AVCC split, adapter, keyframe throttle, fps ladder, motion cap, frame decisions, fit, row compare, share bodies, roster sharing, offer FID). `cargo test --workspace`: 137 pass; `cargo build -p msteams`: no new warnings.

**Dev meeting:** `target/tmp/m11-meeting.json` was missing in every worktree; it was rebuilt read-only from `GET chatsvc /v1/threads/<id>` (the "msteams-rework dev meeting" thread, found in the conversation list): thread id and join URL. It has no meetingCode/passcode, so the join is sent without `meetingData` (not yet tried live).

**Offline measurement** (release `probe share-bench`, 60 s, `top -stats cpu,mem,power` at 1 s; synthetic window 1920×1264 px encoded at 1640×1080, about a 16:10 Retina display's 1662×1080; Boss's video meeting was running on the same Mac, so WindowServer is noisy):

| Content | probe CPU | probe energy (top POWER) | probe RAM | sent | replayd (SCK) | WindowServer |
|---|---|---|---|---|---|---|
| static | 2.5 % | 2.5 | 17 MB | 3.2 fps, 70 kbit/s | 2.0 % (+1.5) | 55 % |
| moving | 4.2 % | 4.2 | 18 MB | 28 fps, 2.3 Mbit/s | 2.1 % (+1.6) | 55 % |
| no capture (baseline) | – | – | – | – | 0.5 % | 46 % |

**Live (4 probe runs in the dev meeting, alone, each under 2 min, each ended by our leave → 204 and `call/end` code 0; no new meeting, nobody invited):**
- Runs 1–2: synthetic window (`--moving`), 30–40 s of sharing. **Verified:** `updateParticipantProperties` 202 and `updateMediaDescriptions` 200 (`code 0`); **the roster shows our endpoint sharing 0.04 s later** (an `applicationsharing-video` stream `sendonly`), and not sharing right after the stop. **The MP's RTCP receiver reports for our sharing SSRC arrive** (0 packets lost, RTT 11–22 ms). **TWCC feedback works:** the estimate climbs from 240 kbit/s to 2.8–4.5 Mbit/s within 6 s, so the target reaches the 2.4 Mbit/s ceiling at 30 fps on moving content. **No PLI storm:** 5 PLI/FIR at the start of each share (the MP asking for a keyframe as receivers attach), none after; 0 NACKs. No REMB was received (the MP relies on TWCC). The join without `meetingData` (the recovered dev meeting file) works. Run 1 counted 21 "encode errors": they were frames VideoToolbox's low-latency rate control dropped at the start (status 0, `FrameDropped`); now counted as `dropped` (17–30 per share, all in the first seconds).
- **Known gap found:** after a share stops, str0m keeps padding at 50 kbit/s (about 145 small packets/s) until the call ends (it pads whenever BWE has an estimate and a sending media has TWCC; no per-media switch). Before the first share there is no padding. Needs a str0m change; documented in docs/calling.md §15.
- Runs 3–4: **the real main display** (Boss allowed it for the measurement), a 5K M28U (5120×2880 backing) → 1920×1080. Optimized build (dev profile at opt-level 3, debug keychain), whole probe process (Trouter, HTTP/TLS, audio silence, SRTP, pacing included), `top` 1 s samples over 60 s of sharing:

| Content (live, 5K display) | probe CPU | energy (top POWER) | RAM | sent | replayd (SCK) | WindowServer |
|---|---|---|---|---|---|---|
| Boss's screen as it was (light activity, ~15 changed frames/s) | 8.6 % | 8.9 | 23 MB | ~15 fps, ~360 kbit/s | 0.9 % | 10.5 % |
| + moving test pattern window (60 Hz) | 9.3 % | 9.6 | 23 MB | 15–30 fps, ~1.2 Mbit/s avg | 1.4 % | 23.6 % (pattern drawing included) |

  The live probe costs more than the offline bench (2.5–4.2 %): SRTP, the pacer and the padding, the call's own work (M10: 1.9 % for an audio-only call), and frame comparisons on a busier source. `powermetrics` (GPU / media engine power) was not run (needs sudo).
- **Not verified:** the picture itself (no other participant; Boss's check A below), the app's Share round trip (button, picker → share, outline, red bar, Stop: it needs clicks in a call; Boss's check A.4). Not done: presence `Presenting` while sharing; system audio sharing; AV1; simulcast/layers; resolution changes with bandwidth (only fps and bitrate adapt); the shared window moving to another display (SCK follows it, the outline only follows its frame).

### Deferred checks (Boss)
**A. See the picture.** In the dev meeting (join URL in `~/Library/Application Support/msteams-rework/dev-meeting.json`, "msteams-rework dev meeting"): join from your phone (Teams app) or official Teams first, camera and mic off. Then in this repo:
1. `swift tools/share-test-window.swift --moving &` (the test pattern window).
2. `cargo run -p probe -- call meetnow 90 --share "msteams share test"`.
3. Expect on the phone/Teams: "Sebastien is presenting" after about 5 s, the colour bars and scrolling numbered lines, a red bar moving left and right, and a mouse cursor if it is over the window. Text should be readable on a laptop; it stops about 5 s before the probe leaves.
4. Or in the app: `cargo run -p msteams`, join the dev meeting, **Share** → pick a window → check the red outline around it and the red "You're sharing" bar → **Stop sharing**.

**B. Official Teams vs us, same content (the M12 comparison; our rows are in the live table above, the official-Teams rows are missing).** Same Mac, nothing else heavy running, power adapter state the same for both runs, each run 60 s after a 10 s settle, alone in a meeting (or with your phone as viewer for both):
1. Content: a Retina display showing the static pattern (`swift tools/share-test-window.swift --fullscreen`) for the idle run, and `--fullscreen --moving` for the moving run. Quit it with ⌘Q.
2. Official Teams: start sharing that display (Share → Screen). In a terminal: `top -l 61 -s 1 -stats pid,command,cpu,mem,power | grep -E "Microsoft Teams|MSTeams|replayd|WindowServer"` and keep all Teams processes (main, helpers/renderer, "Microsoft Teams WebView"/GPU helper): sum CPU and POWER per sample, average over 60 s; RAM = sum of `mem` (or `footprint -p <pid>` for each). Also Activity Monitor → Energy → "12 hr Power" is too coarse; use the "Energy Impact" column averaged by eye over the minute.
3. Us: `cargo build --release -p msteams` (or the probe: `cargo run --release -p probe -- call meetnow 90 --share display`), share the same display, same `top` command filtered on `msteams|probe|replayd|WindowServer`.
4. Write both rows (CPU %, POWER, RAM, fps/bitrate if visible in the viewer's stats) into this table. Optional with sudo: `sudo powermetrics -i 1000 -n 60 --samplers tasks,gpu_power,ane_power` gives per-task energy and GPU/media-engine power for both.

## 2026-11-04: M11 step 1: call audio both ways, the in-app call screen

**Code:**
- `crates/teams-media`:
  - `opus`: a thin safe libopus wrapper (48 kHz mono, VoIP, 32 kbit/s, inband FEC; decode, FEC and PLC). Dep `opusic-sys` without its cmake build, linked statically against Homebrew's `libopus.a` (`.cargo/config.toml`; needs `brew install opus`).
  - `jitter`: pure jitter buffer (3-packet prime, in order, FEC from the next packet, PLC, silence and re-prime after 5 misses, cap 15).
  - `audio`: device lists (`input_devices`/`output_devices`, cpal 0.18, ids persisted as cpal `DeviceId` strings), `Source` (mic, tone, silence) and `Sink` (speaker, discard), a streaming linear resampler, and `Pipeline` (codec, jitter buffer, device queues, talking detection, stats). Devices run at their own rate; we never change it.
  - `Media::start` takes an `AudioConfig`; the media thread encodes our frame and plays out 20 ms each tick. New events `Speaking(bool)` and `AudioError`; `Running::set_muted`.
- `teams-core::calling::merge_roster` (rosterUpdate is a delta).
- `probe call echo|meetnow [secs] [--tone|--audio]` (tone: synthetic out, bot decoded, nothing played; audio: mic and speaker, for Boss only), compact media stats with dBFS levels, `probe audio-devices` (lists devices, plays 1 s of silence on the default speaker). `probe call meetnow` now creates the dev Meet now once (`target/tmp/m11-meeting.json`) and rejoins it on later runs.
- App: `Backend::start_call` (calling Trouter, join or echo test, media on acceptance, mute, keepalive; always leaves and unregisters), `app/src/call.rs` (dark stage: title, timer, tiles with our talking ring, participants panel, Mute/Unmute, red Leave, back arrow with a purple "Return to call" bar). Settings → Devices: Microphone and Speaker dropdowns (saved in settings, `None` = system default), "Make a test call". Calendar: in-app **Join** only for the dev meeting (`MSTEAMS_DEV_MEETING=<json>`); every other meeting keeps "Join (browser)". Leave runs on Leave, window close and quit (blocking, at most 3 s) and on SIGTERM/SIGINT. `NSMicrophoneUsageDescription` in the bundle's Info.plist. Dev aids: `MSTEAMS_DEBUG_OPEN=call:echo|call:dev` (auto-leave after 60 s), `MSTEAMS_DEBUG_CALL_AUDIO=tone`.
- 10 new unit tests (Opus round trip with PLC/FEC, jitter ordering/FEC/late/DTX/overflow, resampler, tone + mute, decode order, roster merge).

**Live (Boss's tenant; alone or with the echo bot; nobody called or invited; every call under 1 min; no mic audio captured):**
- 2 probe echo calls with `--tone`: our -23 dBFS tone comes back from the bot at **-23 dBFS**, 1391–1406 packets decoded, 0 FEC, 10 PLC. CPU (opt-level 3 dev build, whole probe): **6.4 % of one core**, 24 MB.
- **The echo test call creates no chat** (conversation list compared before and after); Boss's 2023 1:1 with the echo bot only moves up.
- **Exactly one new Meet now** ("msteams-rework dev meeting", info in `target/tmp/m11-meeting.json`), then rejoined 3 times (probe once, app twice).
- App, private instance: echo call (screen, roster with the bot, timer, talking ring), Mute by real click (200, roster muted), Leave by real click (204), dev meeting join (alone in the roster), SIGTERM → "call: left" → exit, 60 s auto-leave. Screenshots in `target/tmp/m11/`.
- **My mistake:** one app run in the dev meeting was killed by my screenshot script at 18 s, before its scripted Leave. That leg ended without a leave; the server drops it once media stops. This is why SIGTERM now leaves first.
- **Not verified:** the mic and speaker path by ear (Boss, below); the window-close and quit hooks (same blocking leave as the auto-leave, but not triggered: the app has no quit shortcut to inject, and quitting by app id would hit Boss's instance); whether a Meet now shows in Calendar (if not, the Calendar Join only appears for a dev meeting that is a calendar event); the speaker underrun behaviour on Bluetooth devices.
- **Not done:** echo cancellation (Voice Processing IO): use headphones. Planned approach in `docs/calling.md` §14.
- Side effect: a release probe build was briefly waiting on a keychain prompt (release uses the real keychain item); I killed it, so only debug-keychain builds were used after that.
- **Tests:** `cargo test --workspace` passes (126, 12 in teams-media); `cargo build -p msteams` has no new warnings.

### Deferred checks (Boss, by ear, with headphones)
1. `cargo run -p probe -- call echo 40 --audio` (terminal needs microphone access). Expect the bot's English prompt in your default output, then say something after the beep; about 10 s later you hear yourself. The stats line shows `mic peak` around -30…-10 dBFS while you talk. It hangs up after 40 s (Ctrl-C also leaves).
2. App: `cargo run -p msteams`, Settings → Devices: pick your headset in Microphone and Speaker, then **Make a test call**. Expect the dark call screen, "Test call bot" joining, the timer, the prompt in the headset, your tile's purple ring while you speak, and your voice played back.
3. In that call: **Mute** (ring stays off, mic-off icon on your tile; the bot plays back silence), **Unmute**, then **Leave** (the screen closes).
4. Start another test call and close the window with the red button while in the call: the window should close within about 3 s. Check in official Teams that no test call is still shown as active.
5. Same with Quit from the Dock menu.
6. Optional, dev meeting: `cargo run -p msteams`, then `MSTEAMS_DEBUG_OPEN=call:dev` (or Calendar Join if it shows there). You are alone in it; Leave.

---

## 2026-11-04: M10 step 1: media connects to the MP, we are in the roster

**Code:**
- `crates/teams-media` (new crate). Deps: `str0m` 0.25 (default features off, `aws-lc-rs` backend, already in the lockfile through rustls), `rand`, `log`.
  - `msdp::parse_answer`: the MP's MS-SDP answer → ICE ufrag/pwd, fingerprint, setup, ice-lite, standard candidates (`tcp-pass` → `tcp … tcptype passive`, `MTURNID` dropped), and per m-line the mid, kind, direction, label, `x-source-streamid`, `x-ssrc-range` and PTs, matched by codec name.
  - `Media`: owns the host-candidate UDP socket and a str0m `Rtc` (RTP mode, the offer's extension ids). `local()` gives the offer its ICE credentials and fingerprint. `start(answer)` applies the answer through the Direct API (ICE controlling, DTLS client because the MP is `passive`, audio mid 0 tx/rx streams) and runs the canonical str0m loop on a `media` thread: Opus silence every 20 ms once connected, events (ICE state, connected + DTLS version, stats every 5 s) through a callback.
- `calling::OfferParams` gained `audio_ssrc` (the offer's mid 0 `x-ssrc-range`, which the media stack sends with).
- `probe call`: the offer is built from `Media::local()`; media starts on `call/acceptance`; the echo bot's `/add` now runs in the background (it only returns once our media is up); leave, then stop media and print its counters.
- 3 new unit tests (the capture-d answer, trimmed and redacted: credentials, PTs by name, ranges, stream ids, candidates accepted by str0m; invalid answers; candidate conversion), plus an SSRC check in the offer test.

**Live (4 runs, Boss's tenant, alone, each under 1 min, each ended by our leave → 204 and `call/end`):** 2 Meet now (30 s), 2 echo test calls (40 s, 30 s).
- **Verified:** ICE Checking → Completed in 40–70 ms from our LAN host candidate (192.168.x, home NAT) to the MP's public relay address on UDP 3478 or 3480. DTLS 1.2 completes 100–220 ms after `call/acceptance`. That works with dimpl, so the MP's certificate is ECDSA and we stay on `aws-lc-rs`. **Our endpoint appears in `rosterUpdate` `in call`** 0.1–1.5 s later, and mute/unmute show in the roster. Root evt 115 arrived in 3 of 4 runs, evt 116 after leave.
- **Echo test call:** the bot joins the roster and its audio comes back on SSRC 1000 / PT 111: 1413 RTP packets (88.7 KB) in 40 s, 1147 (79.7 KB) in 30 s. Received only, not decoded or played. With media started on acceptance, the bot's `/add` took 1.33 s instead of 8.5 s.
- **CPU:** release probe, Meet now 30 s: 0.80 s CPU over 41.8 s = 1.9 % of one core, 25 MB RSS (whole process). Debug, echo with incoming audio: 4.4 %, 31 MB.
- **Not as expected:** `POST getAllParticipants` still returns `{"participants":[]}` while we are in the roster, so the roster must come from `rosterUpdate`.
- **Not done:** TURN (TRAP) and ICE-TCP fallback (UDP worked every time, so they were never needed); the data channel and MCP `syn` (not needed for the roster); video receive streams; real audio. The app is unchanged.
- Side effect: two more "msteams-rework probe" Meet now chats in Boss's chat list (nothing posted, nobody invited).
- **Tests:** `cargo test --workspace` passes (116, of which 3 in teams-media), `cargo build -p msteams` has no new warnings.

---

## 2026-11-04: M9 signaling: Meet now and the echo test call, live, no media

**Recon (offline):** Boss's `captures/startup-netlog.json` was parsed with throwaway Python in the session scratchpad (nothing copied into the repo, tokens and ids redacted). It answers the two M8 leftovers: the calling Trouter registration (`ua:"SkypeSpaces"` socket, registrar `appId:"SkypeSpacesWeb"`, `templateKey:"SkypeSpacesWeb_2.6"`, `context:""`, TTL 3600) and TRAP (`GET https://teams.cloud.microsoft/trap/tokens`, `X-Skypetoken` + `api-version: 2`, `expires: 604800` = 7 days; URL from ECS `MDN_TRAP`). `docs/calling.md` §2, §4, §7, §10 updated.

**Code:**
- `trouter`: a `Client` profile (ua, appId, templateKey, reply builder); `run` keeps the chat profile, `run_as` runs another. Request bodies flagged `X-Microsoft-Skype-Content-Encoding: gzip` are inflated (base64 → gzip, zlib fallback), headers matched case-insensitively. `unregister` (`DELETE registrar/<epid>`).
- `calling` (new): `TROUTER` profile whose reply acknowledges `call/acceptance` in the Trouter reply body; builders for MT Meet now, the meeting epconv body, the join/test-call body (`callInvitation` + offer), the echo-bot `/add`, `updateEndpointState` (mute), leave and keepalive; parsers for Meet now, conversation, `call/acceptance`, roster, root `evt` pushes and callback paths; a `Call` that routes callbacks and holds the links; the MS-SDP offer in the web client's 13-line shape (Opus/G.711/G.722 + H.264 only, one host candidate on a real UDP socket, DTLS fingerprint of an `rcgen` self-signed cert). New deps: `flate2`, `rcgen` (ring).
- `probe call meetnow|echo [secs]` (default 30, max 120): logs the sequence with timings; mute, unmute and one keepalive after acceptance; keeps the broker long-poll; always leaves (error, Ctrl-C, timeout) and unregisters the calling socket.
- 13 new unit tests (capture-shaped, redacted payloads): callback links/paths, the acceptance ack reply, Meet now parse, epconv/join/test-call/add/mute/leave bodies, conversation/acceptance/roster/root-event parsers, `Call` routing, offer shape, fingerprint, gzip bodies.

**Live (5 runs, Boss's tenant, alone, each under 2 min 10 s, each ended by our leave → 204 and `call/end`):** 1 echo test call (20 s) and 4 Meet now (30, 120, 25, 20 s).
- **Verified:** calling socket connect + registration; MT create → epconv 201 → join 200; `conversationUpdate` ×4 and `call/acceptance` with the MP's SDP answer (setup:passive, no ice-lite, relay candidates on 3478) arrive on our calling socket, ~0.8 s after the join; our acknowledgement in the Trouter reply is accepted; `updateEndpointState` (post-join, mute, unmute) 200; `callLeg` keepalive 200; leave 204; the echo bot `/add` 202 (after ~8.8 s); broker long-poll 202 with no message.
- **What the MP does without ICE:** nothing; 0 packets to our host candidate, and the call stayed up for the whole 120 s run (no drop observed within 2 minutes).
- **Not met: the roster.** No `rosterUpdate`, no evt 115, and `POST getAllParticipants` returns `{"participants":[]}`. In capture d the roster came ~1 s after acceptance, once ICE+DTLS connected, so roster presence needs media. The coordinator chose to move this check to M10 (plan.md). The cc `participantLegs` GET needs a SEAL token (401).
- **Only unit-tested:** `rosterUpdate`, root `evt` and `conversationEnd` parsing (never received live); incoming calls on the calling registration.
- Side effect: four "msteams-rework probe" Meet now meeting chats now exist in Boss's chat list (nothing was posted in them; nobody was invited).
- **Not changed:** the app (Calendar Join still opens the browser).
- **Tests:** `cargo test --workspace` passes (113, of which 75 in teams-core), `cargo build -p msteams` has no new warnings.

---

## 2026-11-04: M8 part 2, call captures analysed (research and docs only, no app code)

Boss's web-client captures `call-a-meetnow.har`, `call-b-testcall.har`, `call-c-screenshare.har` and capture d (plus the `call-*-webrtc.txt` dumps) were parsed offline with throwaway Python scripts in the session scratchpad. Nothing was replayed or called. `docs/calling.md` is updated (§3–§7 confirmed or corrected inline, new §5d–5f, "Our offer on the wire", §10 statuses and a "Next capture" recipe), with short notes in `docs/protocol.md` and `plan.md`.

- **Confirmed:**
  - epconv, conv, cc and broker all accept `X-Skypetoken` (no 401). The exact `X-Microsoft-Skype-Client`, `endpointCapabilities 73463`, `clientEndpointCapabilities 114259690` and `endpointMetadata {holographicCapabilities:3}` are known.
  - Callback URLs are `<surl>callAgent/<session>/<8hex>/…` on a normal `/v4/f/` surl.
  - Screenshare is reinviteless (`updateParticipantProperties` + `updateMediaDescriptions` mid 11 `sendonly`, tag `<participantId>;ss_N`). The camera works the same way on mid 1, plus `applyChannelParameters`.
  - Mute, raise/lower hand, reactions and leave bodies are known. There is one host candidate and no trickle.
- **Corrected:**
  - Meet now = MT `privateMeeting/schedulingService/create`, then epconv **without** `callInvitation`, then a join POST with the SDP to `conversationController`. The test call = epconv with SDP, then `/add` the `28:` echo bot.
  - There is no `applicationType`. The SDP has `b=CT:4000`, `RTP/SAVP` on video, no Opus `usedtx`, `SATINFB` offered first and AV1 offered. The offer has 13 m-lines: audio, 6 send/recv video, 4 recv-only video, sharing, x-data.
- **Broker `subscribe`** is a 20 s long-poll that only ever returned an empty `message`. It is not the callback channel.
- **Capture d** (`call-d-netlog.json` with raw bytes, `call-d-rtcstats_dump.txt`, sent by the coordinator mid-task): the Trouter websocket frames were decoded from the TLS plaintext.
  - Calling uses its **own** Trouter socket (`go-eu…/v4/c?…&dom=teams.cloud.microsoft`).
  - The SDP answer and the cc links arrive in `call/acceptance` (gzip body). There is no `mediaAnswer` callback. The ack is the Trouter reply body, and `callKeepAliveInterval` is 2700 s.
  - The roster, `conversationUpdate`, `receiveMessage`, `call/end` and root `evt` 115/116 shapes are documented.
  - **The MP answer:** no ICE-lite; relay candidates on UDP 3480 / tcp-pass 3478 with `MTURNID`; `setup:passive` (we are the DTLS client); its own PTs (H.264 107 `42C01E` up to 720p30 at 2 Mbit/s, AV1 116 on sharing); `x-source-streamid` = roster `sourceId`.
  - TURN hosts are `gateway-eu.az.relay.teams.cloud.microsoft` (3478 UDP, 443 TCP/TLS). One `setRemoteDescription` per call (sharing is reinviteless).
- **Still open:** the calling registrar values and the TRAP URL (one startup netlog, no call needed), and the MCP data-channel schemas (need our own media).
- **Safety:** offline only. No calling endpoint was contacted, no Trouter was opened and nothing from the captures was copied into the repo (ids, names, tokens redacted in the docs).
- **Tests:** no Rust code changed, so `cargo test` / `cargo build` were not re-run.

## 2026-11-03: Calls app, call history (no media)

A **Calls** rail item (phone icon, after Calendar like Teams' rail) opens a full-width History page, read from the `48:calllogs` pseudo-conversation (format in `docs/protocol.md`, "Call history"). Read-only: no calls are placed and the history and its horizon are never written.

- `teams-core::calls`: `CallLog::from_message` parses `properties.call-log` into direction, outcome (answered/missed/declined), kind (1:1, group, meeting, phone), the other people (bots and call park left out), the chat thread, start time and duration. `is_missed` = incoming and not answered (declined counts, like a missed call). `teams-core` now depends on `chrono` (std only) for the RFC 3339 times.
- `app/src/calls.rs` (`CallsView`, made at sign-in for the badge): filter chips All / Missed / Incoming / Outgoing; rows with avatar, name (missed in red), a direction icon with "Incoming" / "Outgoing" / "Missed" / "Declined" and the kind, duration, and time ("14:05", "Yesterday 14:05", weekday, then the date). Names missing from the log come from cached profiles, then one middle-tier lookup (`Backend::names`). On hover: **Chat** (the 1:1 through the existing open-chat path, or the group/meeting chat by `threadId`) and a disabled **Call** with the tooltip "Calling arrives with M9"; the header has the same disabled Call button. Pushes on `48:calllogs` refresh the page.
- **Missed-calls badge:** the payload supports it. Missed calls newer than the call history's `consumptionhorizon` (or our own saved "seen" id, kv `calls_seen`, whichever is newer) are counted on the rail. Opening the Calls tab clears it locally only, since we don't write the horizon; official Teams opening its history clears it too (on the next sign-in or tab load).
- Dev aid: `MSTEAMS_DEBUG_OPEN=tab:calls`.
- Tests: `incoming_one_on_one_answered`, `multi_party_with_one_other_person_is_one_on_one`, `group_and_meeting_calls`, `missed_and_declined_count_as_missed_only_when_incoming`, `horizon_and_durations` (redacted real payloads), `when_is_relative_to_now`. All 50 live entries were also parsed in a throwaway test (43 one-to-one, 7 group, 3 of them missed or declined). 100 tests pass; `cargo build -p msteams` adds no warnings.
- **Click-tested** (private instance, `MSTEAMS_DEBUG_CLICKS`; screenshots in `target/tmp/calls/` of the calls worktree): the page in light and dark, the Missed chip (3 red rows), hover actions on a row, the Call tooltip, and Chat on a 1:1 row opening the Dorian Scholz chat.
- **Not verified:** the badge on screen (no missed call is newer than the live horizon, and we can't make one without placing a call; the count is unit-tested), Chat on a group-call row (opens `threadId`, same `OpenConversation` path as the calendar), a phone (PSTN) or meeting entry (none in the history; kinds inferred from `4:` MRIs and `19:meeting_` threads), and live pushes on `48:calllogs`.

## 2026-11-03: M8 call recon, static (research only, no app code)

New `docs/calling.md` with endpoints, sequences, payload shapes, MS-SDP, open questions and a **capture checklist for Boss** (§11: Meet now alone, test call, screenshare alone).

- **HARs:** no calling traffic in any of the four. The only calling-related loads are the `calls-main-app` / `calling-app` UI bundles; there is no `epconv`/`cc`/flightproxy/TRAP request and no calling Trouter registration.
- **Live (read-only):**
  - `probe gtms calling` lists the `calling_*` hosts (flightproxy `epconv`, `emea.cc.skype.com`, `kd`, `udp://…:3478`, registrar, Trouter).
  - `GET 48:calllogs/messages` works. Each record is a JSON string in `properties["call-log"]`; documented in `docs/protocol.md`.
- **Web calling stack, static reverse engineering:**
  - Fetched by chunk id from the live `runtime-<hash>.js`: `calling-pluginless` (3.2 MB), `cmd-trouter`, `services-calling-service-adapters` and the waimea session. Everything is under gitignored `target/tmp/callrecon/`, with notes in `notes-*.md`.
  - **Signaling:** NGC. POST to `calling_conversationServiceUrl`, then server-returned links. Callbacks are Trouter URLs `<surl>callAgent/<session>/<causeId>/call|conversation/...`. Incoming 1:1 calls arrive as eventId 107 (`gp`/`cp` payload) → attach → acceptance.
  - **Media:** standard WebRTC rewritten to MS-SDP (`RTP/SAVP` labels, `x-ssrc-range`, `m=x-data`); no trickle; standard TURN with TRAP credentials; DTLS-SRTP; H.264 42C02A send and Opus `usedtx`; screenshare is an extra `m=video` labelled `applicationsharing-video`.
  - **Data channel:** an MCP control channel.
- **Rust media stack recommendation:** str0m 0.25 (sans-IO) plus `turn-client-proto`/`-rustls` for TURN; webrtc-rs `rtc` 0.21 is plan B. Main risks: no RSA in dimpl (fallback: the openssl feature), and we must write our own TURN TCP/TLS and the MS-SDP translator.
- **Not verified:** all signaling and media shapes are static-only. Every **[capture]** item in `docs/calling.md` is open, mainly:
  - the calling Trouter registration values
  - the token type epconv accepts
  - the `X-Microsoft-Skype-Client` value
  - the TRAP URL
  - the real wire SDP (ours and the media processor's).
- **Safety:** no call or meeting was started, nothing was POSTed to a calling endpoint, and no new Trouter registration was made.
- **Tests:** no Rust code changed, so `cargo test` / `cargo build` were not re-run.

## 2026-11-02: Image viewer and image actions like Teams (Boss request)

Reference: `target/tmp/specs/shots/teams-ref-3.png` (viewer) and `teams-ref-4.png` (hover actions) in the dev workspace. One commit per item:

1. **Viewer.** Header bar with ←, sender, file name, time and **Show message** (closes the viewer and jumps to the message), zoom out/in (×1.25, 25–400 %, scrollable when larger than the pane), and download. ‹ › and Left/Right go through the conversation's images, with no wrap-around; there's a thumbnail strip at the bottom; Esc or ← closes the viewer and gives the composer focus back. Right-click on the image: **Copy image** (the original PNG/JPEG on the macOS clipboard through gpui's `ClipboardItem::new_image`) and **Download** (to `~/Downloads` under the file's name, `name (1).png`… if taken; a "Saved to …" notice). A click beside the image no longer closes the viewer (Teams doesn't either). `ImagePreview` now carries the file name.
2. **Hover actions on inline images.** A Share icon and "…" at the image's top-right. The menu has Open in browser, Download, Share, Copy link and Favorite. Open in browser and Copy link use the file's OneDrive sharing link (`fileInfo.shareUrl`, else `objectUrl`). **Share and Favorite are disabled** (tooltip "Needs a capture"): the HARs have neither a message/file forward nor a file favorite (see `docs/protocol.md`).

- Dev aid `MSTEAMS_DEBUG_CLICKS` (real gpui input events, see How to run): no Accessibility permission was available for Orca Computer Use, and this drives the real handlers.
- Tests: `downloads_never_overwrite`, `viewer_steps_without_wrapping`, `image_file_url_without_share_link_is_the_file`, plus the share link in `image_attachments_are_previews`. 94 tests pass after rebasing on dev (with the emoji work); `cargo build -p msteams` adds no warnings.
- **Click-tested** (private instance, the Dorian Scholz chat, `MSTEAMS_DEBUG_CLICKS`; screenshots `target/tmp/specs/shots/images-*.png` in the dev workspace):
  - Opening the viewer from a thumbnail; Right ×2 to the last image (› hidden); zoom in; viewer download twice (`… .png`, then `… (1).png`, both 746 KB PNGs, then deleted).
  - Right-click → menu → Copy image (the clipboard held a 949 KB PNG; Boss's clipboard text was restored afterwards).
  - Show message; Esc.
  - Hovering shows the overlay; "…" opens the menu; Copy link (copied the `:i:/g/` link); Download from the menu (notice shown, file deleted after).
- **Only built:** Open in browser (it calls `cx.open_url` with the same URL as Copy link), zoom out, clicking strip thumbnails, the ‹ button (the › and Left/Right paths were tested), and the Share/Favorite tooltips.
- Known: when an image is the first thing in a message, the message hover bar (reactions) overlaps the top of the image overlay; that bar is being reworked separately.

## 2026-11-02: Teams hover bar, emoji picker for reactions and compose (Boss request, items 3–5)

Reference: `target/tmp/specs/shots/teams-ref-1.png` (hover bar) and `teams-ref-2.png` (picker), in the dev workspace. One commit per item:

4. **Emoji picker** (`app/src/emoji_picker.rs`, data in `teams-core::emoji`). A popover with "Find something fun" search (every word must start a word of the CLDR name or keywords, name hits first; Enter picks the first hit), Recent (kv `recent_emoji`, newest first, max 30), and Teams' 9 category tabs along the bottom. The table (`crates/teams-core/src/emoji_data.tsv`, 1555 emoji, generated by `tools/gen_emoji.py`) has Teams' reaction key for each emoji. The keys come from Teams' own emoticon catalog, a public CDN JSON found through the desktop client's cache (documented in `docs/protocol.md`, "Emoji picker catalog"); names and keywords come from Unicode emoji-test.txt and CLDR (Unicode License V3, in the file header). Only emoji Teams offers are listed (no flags), so every key we send is one official Teams draws. `chat::reaction_emoji` now checks this catalog first. That fixed 9 wrong guesses in `NAMED_EMOJI` (e.g. `angry` is 😠, `cat` is 🐈) and decodes keys such as `angel`.
3. **Hover bar** like Teams: 👍 ❤️ 😆 🤔 👀 (`like`, `heart`, `laugh`, `think`, `1f440_eyes`, the exact set the HARs load), "More reactions" (opens the picker; the pick is sent as a reaction), a separator, Quote (99, the existing quote/reply), and "…" (the right-click menu, now shared). It floats at the message's top-right in the Teams and Bubbles layouts and in channel cards (card messages now span the card width so the bar sits at the card's corner). The bar stays up while its picker or menu is open. Dev aid: `MSTEAMS_DEBUG_EMOJI=bar|react[:query]|compose[:query]`.
5. **Composer**: a smiley button next to the hint opens the same picker; the pick goes in at the cursor and updates Recent.

- Verified:
  - Live in `48:notes` (via `probe act`, the same `set_reaction` the app uses): `angel`, `1f440_eyes` and `think` were accepted, read back, and drawn as 😇 👀 🤔 by our pills. All three were then removed (users list empty).
  - Private-instance screenshots, in `target/tmp/emoji/` of the feat-emoji worktree: the bar (Teams dark, Bubbles light, channel card light and dark), the picker (Smilies tab dark, "heart" search light), and the composer picker ("cat" search dark, Smilies light).
- Not verified (no pointer control from here; the screenshots use the debug aid):
  - Real mouse hover and clicks on the bar.
  - Esc and click-outside closing the picker (both handled by gpui-component's Popover).
  - Whether Esc in the composer picker also cancels a reply or edit in progress.
  - Official Teams showing a reaction picked here (the keys are Teams' own, so it should).
- Tests: `table_loads_with_teams_keys`, `reaction_keys_round_trip` (every picker key decodes back to its emoji), `search_by_name_and_keywords`, `recent_is_newest_first_unique_and_capped`. 91 tests pass; `cargo build -p msteams` adds no warnings.

## 2026-11-02: Chats look like Teams (inline screenshots, emoji keys, left-aligned layout)

Boss compared the Dorian Scholz chat with official Teams (`target/tmp/specs/shots/teams-official-dorian.png` vs `ours-dorian.png` in the dev workspace). Three fixes, one commit each:

1. **Image attachments inline.** Pasted screenshots are OneDrive files in `properties.files`, shown by us as 📎 links. They carry `filePreview.previewUrl`, an AMS `views/imgo` URL (a ~42 KB downscaled JPEG); the web client draws thumbnails from it (`teams3.har`), and our skype-token AMS fetch gets it (checked live, read-only). `richtext::attachments` now classifies files (image type + AMS preview → `ImagePreview`, else a link). The conversation shows a wrapping row of thumbnails (fit 360×240, never upscaled); a click opens `views/imgpsh_fullsize` (the original) over the conversation, and another click closes it. Documented in `docs/protocol.md` ("Image file attachments").
2. **Emoji keys.** `launch` showed as text. `chat::reaction_emoji` now has a table of Teams' named keys (about 95, from inline emoji `alt`s and reaction keys in the HARs and Boss's cached chats; all of them map), handles `-toneN` skin tones, and turns custom org emoji (`name;{ams id}`) and unknown keys into `:name:`, never a bare key. Inline emoji without `alt` fall back to their `itemid`. Used by reactions, Activity and the chat list.
3. **Teams layout (default).** Chats: every message on the left with a 32 px avatar, bold name + time per group, 15 px text without a bubble, a 3 px accent bar on our messages, a hover background, bigger reaction pills (count only above 1) followed by a "+" add-reaction button that opens the quick reactions inline. "Seen" sits at the right under our newest message. Settings → Appearance → **Message layout: Teams / Bubbles** keeps the old style (stored in settings, applied as a gpui global; `MSTEAMS_DEBUG_LAYOUT=teams|bubbles` overrides it for screenshots). Channel cards are unchanged.

- Tests: `image_attachments_are_previews`, `emoji_without_alt_uses_its_key`, `thumbnails_fit_without_upscaling`, and more cases in `reaction_keys_to_emoji`. 87 tests pass; `cargo build -p msteams` adds no warnings.
- Verified (private-instance screenshots in the dev workspace, `target/tmp/specs/shots/convparity-*.png`): the Dorian chat in Teams layout light and dark (inline screenshots, 🚀 and 👍 pills, accent bar, Seen), in Bubbles (light), the Settings page with the new option, and CI/CD Infrastructure › AWS Alarms (cards and the jump marks unchanged).
- Not verified by click: opening and closing the full-size viewer, the add-reaction button and its picker, switching the layout in Settings, the hover toolbar and right-click menu in the new layout (code paths unchanged).
- Some emoji names are best guesses where no `alt` was seen (e.g. `follow` 👉, `stone` 🗿, `holidayspirit` 🎄); custom org emoji show as `:name:` rather than their AMS image.

## 2026-11-02: Light theme separates the window areas, like Teams (Boss request)

- Bug: in light mode the top bar, rail and chat list were all `#ebebeb`, the conversation was `#f5f5f5`, and the default divider (`#e5e5e5`) was barely visible against them, so the areas blended together.
- The new `Palette::list_pane` gives the Chat/Activity list its own surface: `#f5f5f5` in light, and `#141414` in dark (same as before). The rail and top bar stay `#ebebeb`, the conversation body (`chat_bg`) is now `#fafafa` under its white header, and the light `theme.border` is `#e0e0e0`, so the existing 1px dividers between panes and under the headers show. The dark palette is unchanged.
- Verified: private-instance screenshots in light (chat with an open conversation, Activity, calendar, settings) and dark (chat, unchanged), in `target/tmp/lightsep/` (gitignored). `cargo test --workspace` and `cargo build -p msteams` are clean. Not checked: the search results page (it uses the same pane chrome).

## 2026-11-02: Search-term marks readable in dark theme

- Bug: after jumping to a message from search, the `<mark>`ed terms had gpui-base's fixed light-yellow background (`#fef08a`) under the white dark-theme text, so they were unreadable.
- gpui-base's HTML `<mark>` only sets a background (no text colour), so `search::mark_terms` now takes the colour and emits `<mark style="background-color: …">`. The colour comes from the new `Palette::mark`: `#fef08a` in light (unchanged), muted amber `#8a6400` in dark (about 5:1 contrast with the light text).
- The results page and suggestions only bold the hits (`shell::highlighted`), with no background, so they were not affected and are unchanged.
- Verified: private-instance screenshots (`MSTEAMS_DEBUG_THEME=dark|light`, `MSTEAMS_DEBUG_OPEN=jump:`/`search:PlatformTerraformDeployRole deleting secret`). The jumped-to message is readable in both themes, and the results page is unchanged. `cargo test --workspace` and `cargo build -p msteams` are clean.

## 2026-11-02: Channel threads as cards (Boss report)

- Bug (Boss): in channels, replies looked like chat messages floating between posts (ours right-aligned in a lavender bubble), so you couldn't tell which post they belonged to.
- Now, as in Teams, each thread is one card (white, or `#292929` in dark, with a thin border and rounded corners):
  - The post on top (32 px avatar, name, time, subject, body), then a divider.
  - Then the replies, indented, with 24 px avatars, all left-aligned and without bubbles (ours too).
  - "Show N earlier replies" sits inside the card above the replies, and "↩ Reply" is in a footer at the bottom of the card.
  - There's 16 px between cards. 1:1 and group chats are unchanged.
- How: rows stay one per message (`thread_rows` sets each row's `CardPart`: top, bottom, divider), and `card_frame` draws that row's slice of the card. This keeps the variable-height list's measured heights, splicing and jump-to-message per message, which a whole thread per row would lose (a jump to a reply in a long thread could only reach the thread's top).
- Gotcha: the list measures a row without its margins, so the space between cards is padding on an outer wrapper. A margin pushed the post's last line under the next row and put jumps 16 px off.
- `theme::Palette` gains `card` and `card_border`. Dev aid: `MSTEAMS_DEBUG_THEME=light|dark`.
- Tests: `channel_threads_are_cards` (post, divider, footer, collapsed link, replies without their post, notice-only threads stay plain) and `chats_have_no_cards`. 84 tests pass.
- Verified (private-instance screenshots, light and dark):
  - CI/CD Infrastructure › AWS Alarms (`jump:` to Boss's reply): post → divider → replies → Reply, and the jump tint inside the card.
  - ADNOC Private Cloud: a collapsed thread with "Show 3 earlier replies".
  - A 1:1 chat (Dorian Scholz) and a group chat, unchanged.
- Not verified by click: the hover toolbar, the right-click menu, and the "Reply" and "Show earlier" clicks inside cards. The code paths are unchanged, only re-parented.
---

## 2026-11-02: Search suggestions dropdown floats above the results page

The top-search dropdown was an absolute child of the top bar, so the search results page (painted after the top bar) drew over it and its cards caught hovers through it. It is now wrapped in `deferred(..).with_priority(1)` and `.occlude()`d (`shell.rs` `render_top_bar`). New dev aid `MSTEAMS_DEBUG_OPEN=suggest:<q>` opens the results page with the dropdown over it.

- **Verified:** private-instance screenshot with `suggest:netbird` shows the dropdown opaque and fully above the results cards (`target/tmp/specs/shots/search-dropdown-fixed.png`). The grey "tint" in Boss's shot was the results cards' `theme.secondary` background bleeding through, not the jump highlight. `cargo test --workspace` and `cargo build -p msteams` clean.
- **Not click-tested:** Esc / click outside to close and Enter to open results (handlers unchanged).

## 2026-11-02: Ponytail review fixes (Must fix + Should fix)

All "Must fix" and "Should fix" findings of `ponytail-review-2026-11-02.md` (Part 1 #1–#20, Part 2 #2–#5), one commit each (`Fix #N: …`), plus a 20 s "Seen" refresh. Tests: 55 → 82.

- **Fixed, with a regression test:**
  - #1 AMS token leak (`ams::is_ams_url` parses the URL: https plus an AMS host only).
  - #8 Link schemes (http, https and mailto only) and `"` escaping.
  - #2 Token expiry uses `SystemTime`.
  - #3 A revoked sign-in (`invalid_grant`, `interaction_required`) shows the sign-in screen.
  - #9 HTTP timeouts (30 s, connect 10 s) and a 20 s websocket handshake limit; P2#3 the splash gives way after 15 s.
  - #4 Edit keeps mentions, emoji, inline images and the quote (`richtext::edit_parts`, `chat::edited`).
  - #6 The section retry is recomputed from fresh folders (`FolderOp::rebase`), and only after a server rejection.
  - #14 No history gap after more than 1,000 new messages (per-conversation gaps filled by scroll-back).
  - #17 Profile fetch is best effort, with placeholder rows for unreturned users.
  - #18 The presence subscription continues past a failed batch.
  - P2#4 and P2#5 Activity: `isread` is cached before the server call; the mark-all bookmark is saved.
  - #15 Images: retried after 60 s, LRU byte budgets, and 6 avatar downloads at a time.
  - #19 Calendar: no crash when midnight doesn't exist (DST), day overlap test, stale week responses dropped.
  - #7 Message actions look the message up by id.
  - #10 Only `NewMessage` notifies, reorders or marks unread.
  - #11 Read receipts only while the window is active.
  - #12 Rows are spliced instead of reset, and parsed bodies are memoized.
  - #13 Out-of-order sidebar results are dropped; collapse merges the folder response instead of resyncing.
  - P2#2 Drag down one place or to the end (drop on the section header).
  - #20 `Sidebar::is_channel`.
  - Seen: horizons re-read every 20 s while a chat is open and the window is active.
- **Fixed without a unit test** (needs gpui, the network or the Keychain; checked by build):
  - #16 Keychain save is non-fatal.
  - #5 Draft kept on a failed send; the post-send sync is no longer an error.
  - The UI wiring of #9 (splash), #11 (window activation), #12 (scroll) and the Seen timer.
- **Verified live (Boss's tenant; writes only in `48:notes`, cleaned up):**
  - An edited image message kept its image and `amsreferences`.
  - Reaction, edit and delete arrive as `MessageUpdate`, a new message as `NewMessage` (`probe listen`).
  - `backwardLink` keeps `startTime`.
  - Screenshots of a private instance: chat with image, reactions and "Seen"; calendar; channels filter.
- **Partially fixed or not verified:**
  - Edit still drops other formatting (bold, lists, code), as before.
  - The exact stale-folder-version error body wasn't seen, because probing it would write to real sections. Any server rejection is retried once.
  - `@thread.skype` channel ids weren't seen on this tenant.
  - A deleted latest message no longer updates the chat preview: the preview waits for the next resync.
  - Scroll keeping (#12) and the window-activation behaviour (#11) still need a click-through by Boss.

## 2026-11-02: "Seen" / "Seen by" read receipts

- The HARs show the web client reading members' read positions from `GET /v1/threads/{conv}/consumptionhorizons`; written up in `docs/protocol.md`.
- `teams-core::chat`: `consumption_horizons`, `parse_horizons` and `seen_by`, with tests.
- `ConversationView`:
  - Under our newest message, an eye icon with "Seen" (1:1), "Seen by N" or "Seen by everyone" (group chats). Hovering shows who has seen it.
  - Not shown for channels or chats with more than 20 members (as in Teams).
  - Horizons are re-fetched on open, on resync and on every new message in the open chat. There's no polling: no read push was found.
- Our own receipts: no gap. `send_read_receipt` already runs on open and on every new message from someone else in the open chat.
- Verified live:
  - The endpoint answers for both 1:1 and group chats.
  - Screenshots from a private instance show "Seen" in a 1:1 chat and "Seen by everyone" in a group chat.
  - Our own horizon PUT works (`probe act 48:notes read …`).
- Not verified:
  - Whether Trouter pushes another member's read. A 25-minute listen saw no horizon change, and our own PUT on `48:notes` produced no push.
  - Until that's known, "Seen" updates only when the chat reopens, a resync happens or a new message arrives (no 10 s polling like the web client).

## 2026-11-02: Jump to the message from search and Activity

- Clicking a message hit (top-search suggestions, results page) or an Activity item now opens the conversation **at that message** instead of the bottom:
  - The search hit's `InternetMessageId` is the chatsvc message id (`teams4.har`, written up in `docs/protocol.md`); Activity items already carry `message_id`.
  - If the message is cached but older than the shown window, the window widens to reach it (`Store::count_since`).
  - Otherwise older history pages back (`load_older`, ~50 messages a page) until it's found, with a "Finding the message in older history…" line. The cap is 60 pages; past it, or at the beginning, the view stays at the newest messages and the status bar says it couldn't be found.
  - Channel replies inside a collapsed thread expand that thread.
  - The message is put at the top of the list and stays there across the refresh that follows, until the user scrolls.
- The message's bubble and row are tinted (theme primary), held 1.5 s then faded over 1 s, starting from its first paint.
- From search, the query's words are marked (`<mark>`) inside that message's text (`search::mark_terms`, tested: only text, never tags or entities).
- Dev aids: `MSTEAMS_DEBUG_OPEN=jump:<q>` opens the first message hit; `activity:<n>` opens the n-th cached Activity item's source without marking it read.
- Verified live (private instance, screenshots):
  - `jump:kubernetes`: a group chat opened at 23/10 (cached), tinted, "kubernetes" marked.
  - `jump:postgres migration`: a message from 27/08 in a busy chat, found by paging older history (about 33 pages over two runs), "migration" marked.
  - `activity:4`: a channel reply opened at that reply, tinted.
- Not verified live: the not-found fallback message, and expanding a collapsed thread to reach an old reply (only in code). A cold cache can need more than 60 pages for very old messages in very busy chats (≈0.4 s a page).

## 2026-11-02: Activity read state persists

- Bug (Boss): the Activity badge came back after restarting the app. Opening an item only changed local state, and Mark all as read sent a horizon that Teams doesn't use for item read state.
- `captures/teams5.har` (click two items, then Mark all as read) showed the real requests; written up in `docs/protocol.md`.
- Fix:
  - Opening an item sends `isread=true` for it (`chat::set_message_read`) and updates the cached copy.
  - Mark all as read also sends `consumptionHorizonBookmark = "0;now;0"`, as Teams does.
  - On load, the feed's bookmark is fetched (`chat::conversation_properties`, `activity::read_before_ms`); items older than it count as read.
- Boss confirmed that Mark all as read clears the badge in official Teams, and after the fix nothing shows unread on restart.
- Known gap: an item read on another device stays unread here until the cache refetches it, because incremental sync only fetches newer items.

## 2026-10-30 (night 10): search layout, Activity filters, closable errors, section version fix

- **Search, less cramped:**
  - Suggestions: two lines, sender avatar, location line, a "Press Enter to view all results" footer, and a wider dropdown.
  - Results page: centred at a 900 px maximum width, more padding, an avatar column, and the location in a header strip.
  - Message hits now request the web client's extension fields, which brings the sender MRI and therefore real avatars.
  - Substrate returned no `<c0>` hit markers for these queries, so query terms are bolded client-side (`search::term_ranges`, tested).
- **Activity, like Teams:**
  - Unread / @Mentions / Tag mentions chips, a search-icon text filter, and a "…" menu with Mark all as read and Notification settings.
  - Type badges on avatars (@, reaction emoji, ✎ post, ↩ reply, 📅, 📞), titles wrapping to two lines, "Team › Channel" / "Chat with …" locations, an unread accent bar, and a variable-height list.
  - `activity::Kind` added.
  - Mark all as read sends a read receipt on the newest `48:notifications` item. **Not yet confirmed that Teams treats this as "all read"**; to check.
- **Settings → Notifications:** Desktop notifications on/off, and Only @mentions and 1:1 chats. Both are applied to the banner rules.
- **Errors:** status messages now have Copy and ✕. Errors persist and are logged (`log::error!`); info messages fade after 5 s.
- **Bug fix (likely the error Boss saw):** collapsing a section discarded the server's response, which left a stale `folderHierarchyVersion`, so the next section change was rejected. It's now applied. Folder operations also **refetch and retry once** after any failure, and the error text includes both attempts.

## 2026-10-30 (night 9): new-Teams chat list, sections, drag and drop, top search (Boss redesign)

Boss asked for Teams' chat model instead of pin/unpin. `captures/teams4.har` supplied the APIs; written up in `docs/protocol.md`.
- **Unified Chat list** (`app/src/chat_list.rs`, a pure builder with 4 tests):
  - User sections in server order (Favorites plus custom `UserCreated` folders, skipping `isDeleted` tombstones), then "Chats" (by recency), then "Teams and channels" (teams with expandable channels).
  - Filter chips: Unread, Channels, Chats, Meeting chats. The Teams rail tab was removed.
- **Sections** (`teams-core::csa`): `add_folder` (AddFolder), `rename_folder` (PUT `folderName`), `delete_folder` (DELETE), `move_item` (AddItem to the new folder + RemoveItem from the old, in one request), `reorder_folder` (`ReorderItems` with the full order), `set_folder_expanded` (PUT `isExpanded`).
  - Responses can be **partial** (only the changed folders), so `ConversationFolders::merge` applies them.
  - Errors can come back as **200 with an `error` object**; these are now treated as failures.
  - Verified live: a full create → rename → add → reorder → collapse → delete cycle on a throwaway section, then cleaned up. Learned along the way that an item can only belong to **one** folder (`ConversationAlreadyLinkedWithFolder`) and that deleted folders stay in responses with `isDeleted: true`.
- **Drag and drop** (gpui `on_drag`, `on_drop`, `drag_over`):
  - Dropping within a section reorders, with instant local feedback and server confirmation.
  - Dropping onto another section's row or header moves the item; dropping onto "Chats" removes it from its section.
  - Channels can be dragged into sections.
  - The section header right-click menu has Rename and Delete. The folder+ button creates a section with inline name entry.
- **Right-click on rows:**
  - Move to *section* / Move to Chats, Mute/Unmute, Mark unread/read.
  - **Copy link** in Teams' deep-link format (`app/src/links.rs`, tested).
  - **Channel notifications** (`teams-core::notifications`, NSS): `POST {middleTier with /mt/ → /nss/}/v1/me/notificationSettings/team/{team}/channel/{channel}?threadTenantId=` with `{allNewPosts, includeReplies, channelMentions}`. An empty `{}` means the defaults (Off / false / BannerAndFeed).
  - Verified live: set to Feed, read back, restored.
- **Search split, as requested:**
  - The list search box filters chats and channels by name live, and shows People (directory search, 350 ms debounce).
  - **Top search bar** (⌘E): debounced message suggestions in a dropdown; Enter opens a results page with All, Messages, Files and People tabs (`search::files` added, verified live).
  - The Channels and Group chats tabs aren't shown yet: their Substrate entity types (`TeamsChannel`, `Chat`) returned no results in the capture, so their shapes are unknown.
- Fixed while testing: results cards collapsed to one line because gpui flex children shrink by default in a fixed-height scroll column. They're now `flex_none`.
- Screenshots now use a **separate app instance closed by PID** (`target/tmp/shot.sh`), so Boss's running instance is never killed.

## 2026-10-30 (night 8): teams3.har → chat management, search, group/team pictures

- `captures/teams3.har` analysed (complete, 1,398 entries). Written up in `docs/protocol.md`.
- **Chat management** (verified live on one chat, then restored: pin, unpin, mute, unmute):
  - Pin/unpin: `csa::set_pinned` uses CSA `POST …/teams/users/me/conversationFolders` with an `AddItem` or `RemoveItem` action on the Favorites folder, plus `folderHierarchyVersion`.
  - Mute: `chat::set_muted` sets `properties?name=alerts` to `"false"`/`"true"` (as strings).
  - Mark unread: `chat::mark_unread` sets `consumptionHorizonBookmark = "{msgId};{now};{clientId}"`; `clear_unread_bookmark` sets it to `"0;{now};0"`.
  - Mark all read: `chat::mark_all_read` sends `PATCH /v1/users/ME/conversations` with a horizon for each conversation. Not wired to the UI yet.
  - UI: right-clicking a chat row offers Pin/Unpin, Mute/Unmute and Mark as unread/read.
  - **Not done: hide/delete chat.** The capture had `unpinnedTime` + `historyHiddenTime` set together, which may be Teams' *delete chat*; waiting for Boss to confirm before implementing.
- **Search** (`teams-core::search`, Substrate with a `substrate.office.com` token plus `x-anchormailbox: Oid:{oid}@{tid}`):
  - Messages: `POST /searchservice/api/v2/query` (Message entity, Teams source). Hits include `ClientThreadId`, `InternetMessageId`, sender, a highlighted summary and team/channel.
  - People: `POST /search/api/v1/suggestions` (peoplepicker scenario).
  - Verified live for "netbird" (messages) and "tristan" (people).
  - UI: a search box at the top of the chat list showing People and Messages results; click opens the chat; Esc clears. `MSTEAMS_DEBUG_OPEN=search:<q>`.
- **Group chat and team pictures:**
  - Group chats: `mergedProfilePicturev2?usersInfo=[…]` with up to 3 members.
  - Teams: `profilepicturev2/teams/{groupId}`, where `groupId` comes from CSA channels.
  - The avatar cache is generalised over people, group chats and teams.
- Remaining M7 from the capture:
  - **Files** (OneDrive/SharePoint): plan to use Graph `/me/drive` and the team drive via `groupId`, since the web client uses SharePoint's own REST.
  - **Org chart**: not in the capture; Graph `/users/{id}/manager` and `/directReports` to try.

## 2026-10-30 (night 7): resource bar setting

- Settings → Appearance → **Show resource usage bar** (on by default). When it's off, the `StatsView` entity is dropped, so CPU/RAM sampling stops too. The bottom bar still appears while there's a status message (e.g. "Offline, reconnecting…").
- Boss is recording `captures/teams3.har` in the meantime.

## 2026-10-30 (night 6): right-click actions, profile pictures (Boss requests)

- **Message actions moved to a right-click menu** (gpui-component `ContextMenuExt` with `PopupMenuItem`):
  - Reply (quotes in chats, thread reply in channels) and Copy text.
  - Edit and Delete on your own messages.
  - The hover toolbar now only has the 6 quick reactions.
- **Profile pictures:**
  - API: `teams-core::mt::profile_picture` calls `GET {middleTier}/beta/users/{me_oid}/profilepicturev2/{mri}?displayname=…&size=HR96x96`, which returns `image/jpeg`. 404 or 204 means no picture.
  - `AvatarCache` in the app keeps pictures in memory and on disk (`~/Library/Caches/msteams-rework/avatars`), refreshed after 24 h. An empty file records "no picture", which avoids repeated requests.
  - Pictures download on first use and the UI redraws when they arrive.
  - Shown in 1:1 chat rows, message senders, the Activity feed, profile cards and the rail (you). Group chats still show initials; Teams' merged group pictures are a follow-up.
- The status menu now closes when you click outside it (`on_mouse_down_out`).

## 2026-10-30 (night 5): M7 part 1, the non-capture features

- **Activity feed** (`teams-core::activity`): the `48:notifications` messages carry `properties.activity` with activityType/Subtype, preview, source thread/message, actor and topic. They're parsed into entries such as "Martin Oehler posted in CI/CD Infrastructure" or "Jan reacted 😆 to your message".
  - Activity tab with an unread count on the rail, live updates from pushes, and click to open the source chat or channel.
  - `48:*` conversations no longer trigger a sidebar resync.
- **Profile cards:** click a sender's avatar or name. The card shows job title, department and email (mailto), from the cache or fetched from the middle tier.
  - **Chat** opens the existing 1:1. Starting a new 1:1 needs the create-chat API: to capture.
- **Channel threads** collapse to the last 2 replies, with a "Show N earlier replies" link.
- **Theme:** System, Light or Dark in Settings, with a dark Teams palette. `theme::palette(cx)` provides the chat surfaces for both modes.
- **Calendar** (`teams-core::calendar`):
  - Data: middle tier `GET {middleTier}/v2.0/me/calendars/default/calendarView?StartDate=&EndDate=&shouldDecryptData=true`, with the Bearer spaces token, `x-skypetoken` and the web client's `x-ms-client-*` headers.
  - Each event includes `skypeTeamsMeetingUrl` and `skypeTeamsDataObject.cid` (the meeting chat).
  - UI: Day, Work week and Week grids, Today and ‹ › navigation, overlapping events placed side by side, a current-time line, a details panel, **Open chat** (meeting chat) and **Join** (browser link until M9+).
- Debugging note: piping `probe get … 2>&1 >file | head -1` killed probe with SIGPIPE before it wrote the body, which looked like "200 with empty body". It wasn't a server problem.
- `probe get graph <path>` added. Graph works with the Teams FOCI token (calendarView tested).
- Waiting on `captures/teams3.har`: chat management (pin, mute, mark unread), search, files, people/org chart.

## 2026-10-30 (night 4): quoted replies, settings, hidden chats

- Boss checked the M6 notifications, badge and status. M6 is done.
- **Quoted replies in chats** (Teams' "Reply"):
  - The message starts with a `<blockquote itemtype=…/Reply itemid={id}>` containing the author (`strong itemprop=mri`), a time marker and a `<p itemprop=preview>` (at most 200 characters).
  - `properties.qtdMsgs` is sent as a JSON string; the server normalises it and sets `hasValidMsgReferences` itself.
  - Verified live in `48:notes`, then cleaned up.
  - In the UI, the hover toolbar has ↩. In chats it quotes the message, with a "Replying to Name: …" banner and Esc to cancel. In channels it starts a thread reply.
- **Settings panel:** the gear at the bottom of the rail opens it. Settings are stored as JSON in the cache database (`kv['settings']`).
  - First setting: **Show hidden chats**, off by default. 1:1 chats are always listed, because CSA marks all of them hidden. Hidden group chats show only when the switch is on. This was Boss's decision.

## 2026-10-30 (night 3): M6 presence and notifications (checks deferred)

### Done
- `teams-core::presence` (UPS through `regionGtms.presenceUPS`, with Bearer `presence.teams.microsoft.com` plus `x-skypetoken` and the web client's `x-ms-*` headers):
  - `report_endpoint` (`PUT me/endpoints/`)
  - `force_availability` (`PUT`/`DELETE me/forceavailability/`)
  - `get` (`POST presence/getpresence/`)
  - `subscribe` (`POST pubsub/subscriptions/{epid}` with `trouterUri = {surl}unifiedPresenceService`, batches of 100)
  - The `Availability` enum maps unknown values to `PresenceUnknown`.
  - Tests.
- Trouter now exposes `Connected { surl }` and pushes as `{path, body}`. Presence pushes arrive on `…/unifiedPresenceService` with a `{"presence":[…]}` body.
- **Verified live:** reading your own presence; setting it to the same value (DND, so nothing changed for colleagues); subscribing to 51 one-to-one partners gave a snapshot push within about 0.5 s, with rich activities (InACall, InAMeeting, Presenting, OutOfOffice, OffWork…).
- App:
  - Presence dots on 1:1 chats in Teams' colours (purple for out of office).
  - The 1:1 conversation header shows status text, e.g. "Do not disturb · Presenting".
  - Your avatar and dot at the top of the rail open a status menu: Available, Busy, Do not disturb, Be right back, Away, Appear offline, Reset.
  - Auto-Away: system idle of 5 minutes or more is reported through `me/endpoints`, checked every 30 s using CoreGraphics idle time.
  - New chats are subscribed for presence after each sync.
  - Notifications: native macOS (`UNUserNotificationCenter` via gpui), tagged by conversation; clicking one opens the chat.
    - Skipped for your own messages, edits, muted chats, while on Do not disturb, and for the chat you're looking at.
    - Opening a chat dismisses its notification.
  - Dock badge: the number of unread, non-muted chats (AppKit `NSDockTile`).
  - `scripts/bundle-macos.sh [debug|release]` builds `target/<p>/msteams.app` (bundle id `dev.msteams-rework.app`, ad-hoc signed). Notifications need a bundle.
- **Chat list rebuilt the new-Teams way:**
  - **Favorites** (CSA `conversationFolders`, user order: chats, meetings, channels, teams, notes to self) then **Chats** (everything else, by recency). Favorites keep their place when new messages arrive.
  - **Bug fixed:** we used to drop every chat flagged `hidden`, but CSA flags **all** 1:1 chats as hidden, so no 1:1 chat was shown. There's an open question about 38 old hidden group chats; see Deferred checks.
- Reaction keys like `2795_heavyplussign` or `1f469_200d_1f4bb_…` are decoded to emoji (➕, 👩‍💻).

## 2026-10-30 (night 2): M5 compose implemented (UI checks deferred)

### Done
- **API** (`teams-core::chat`):
  - `send(Outgoing{html, mentions, ams_refs, reply_to})`, `edit`, `delete` (soft), `send_typing`, `set_reaction` (add/remove), `mark_read` (consumption horizon), `get_message`.
  - Channel replies go to `{conv};messageid={root}`.
  - Mentions use `<span itemtype=…/Mention itemid=i>` plus a `properties.mentions` JSON string.
- **AMS image upload** (`teams-core::ams`): create the object, then PUT the bytes to `content/imgpsh`.
  - **AMS returns 400 "platform id could not be created" unless the request carries the web client's identifying headers** (`x-ms-client-version: 1415/…`, `ms-cv`, `x-ms-migration`, `x-ms-test-user`, plus a browser User-Agent).
- `Message` now keeps every unknown field (`#[serde(flatten)] extra`), so the cache really does round-trip the server JSON. It also exposes `root_message_id` and `reactions(me)`.
- `richtext::compose_html`, a markdown subset: paragraphs, `<br>`, fenced code, `inline code`, **bold**, _italic_, autolinks; `snake_case` is not italicised. Also `html_to_plain` for editing. Tests added.
- **App:**
  - **Composer** (`app/src/composer.rs`):
    - Enter sends, Shift+Enter inserts a new line; the box auto-grows to 10 rows.
    - Typing notifications at most every 4 s.
    - `@` mention picker: chat members, or recent senders in channels.
    - Pasted images show as thumbnails (✕ removes one) and are uploaded on send.
    - Edit mode and reply mode each show a banner; Esc cancels.
  - **Conversation:**
    - A hover toolbar with 👍 ❤️ 😆 😮 😢 😡, plus ✎ (edit) and 🗑 (delete) on your own messages.
    - Reaction pills under messages, outlined when one is yours; clicking toggles.
    - Read receipt for the newest incoming message.
    - **Channel threads:** each post is followed by its replies, indented, with "↩ Reply".
  - Each action calls the API, re-fetches that one message into the cache, then reloads the view. Sending syncs the conversation.

### Verified
- Live in `48:notes` with `probe`: send, edit (content plus `edittime`), react, un-react (the `users` list for that key empties), mark read, typing, image upload (fetched back with 200), delete.
- Not run live, to avoid notifying or posting for colleagues: sending with @mentions and channel thread replies. Their request format is covered by unit tests.
- The GUI renders the composer and the deleted-message state. Interactive checks are in the **Deferred checks** list in `plan.md`.

### Known gaps (tracked)
- Channel threads show every reply; Teams collapses long threads. Polish in M7.
- Formatting toolbar, GIF/sticker picker and full emoji picker: M7.
- Read receipts ("Seen by") aren't shown yet. We send ours, but don't display other people's.

## 2026-10-30 (evening 2): M4 real-time (pending Boss device checks)

### Done
- `teams-core::trouter`: the Trouter `/v4/c` client. The protocol was taken from the web client's WebSocket frames in the HAR.
  - It opens the socket directly; the old `/v4/a` handshake is no longer used.
  - Auth: `user.authenticate` with an **`ic3.teams.office.com`** bearer token.
  - On `trouter.connected`, it registers with the registrar (`TeamsCDLWebWorker`, TTL 3600) using `X-Skypetoken`.
  - Every `3:::` push is acknowledged, echoing `MS-CV` and `trouter-request`.
  - `trouter.message_loss` is acknowledged with `trouter.processed_message_loss`, then the app resyncs over REST.
  - Ping every 30 s. A watchdog treats 95 s of silence as a dead socket.
  - It reconnects proactively every 50 min to keep tokens and registration fresh, with exponential backoff from 1 s to 60 s.
  - 4 tests.
- `chat::send_html`, using the web client's exact body. `probe send <conv> <text>` and `probe listen [secs]` were added.
- App:
  - The backend stores pushed `NewMessage` and `MessageUpdate` events in SQLite, then emits UI events.
  - The shell moves the chat to the top with a new preview and time, marks it unread unless it's open or the message is yours, and re-reads the open conversation from the cache.
  - An unknown chat triggers a sidebar sync. `ConversationUpdate`, `ThreadUpdate`, (re)connect and `message_loss` also trigger a sidebar sync plus a refresh of the open conversation.
  - "Name is typing…" shows in the conversation header (from `Control/Typing`, cleared after 6 s or on `ClearTyping`).
  - The status bar shows "Offline, reconnecting…" while the socket is down.
- **Fix:** the sync functions held the store lock across network calls, so UI reads could stall for seconds. `teams-store::sync` now takes `&Mutex<Store>` and locks only around each SQLite call.

### Verification so far
- `probe listen`: connected and registered in about 1 s.
- `probe send 48:notes …` (your private notes-to-self chat) produced a `NewMessage` push about **0.3 s** after sending.
- GUI: a note sent from `probe` appeared live in the open conversation within the 2 s capture.

### Waiting on Boss
- Send a message to yourself or a colleague from your phone: it should appear in the app within about 1 s, and the chat should jump to the top.
- Sleep the Mac for a minute, wake it, then switch Wi-Fi. The status bar should show "Offline, reconnecting…" briefly, then recover, and messages sent meanwhile should appear.

### Notes
- `48:notes` (your private notes-to-self chat) is not part of the CSA chat list. Teams shows it as a pinned chat; that's tracked for M7 (chat management).

## 2026-10-30 (late): M3 GUI shell (pending Boss checks)

### Done
- **App** (`app/`), built on gpui and gpui-component:
  - Teams layout: left rail (Activity, Chat, Teams, Calendar), list pane, conversation pane, status bar.
  - Teams palette: brand `#5B5FC7`; lavender bubble `#E8EBFA` for your own messages; white bubbles on a `#F5F5F5` chat background. Light mode only for now.
  - Chat list: virtualised (`uniform_list`), sorted by last activity, unread in bold, local-time stamps, initials avatars.
  - Teams tab: expandable teams with their channels (General first).
  - Conversation:
    - virtualised list anchored at the bottom, opening at the newest message; older history loads when scrolled to the top
    - grouped headers (same sender within 5 minutes), your messages right-aligned
    - "Edited" and "deleted" states; one-line notices for calls and system events
  - Rich text: `teams-core::richtext` turns Teams microdata into plain HTML, which `gpui-component`'s `TextView::html` renders.
    - Emoji images become the actual emoji characters.
    - Mentions become `mention:` links.
    - In reply quotes, the author goes on its own line.
    - Code-editor marker paragraphs are dropped.
    - 7 tests.
  - Inline AMS images are downloaded with `Authorization: skype_token …` (`teams-core::ams`) and cached in memory. A placeholder shows until the download finishes, then the view re-renders.
  - Startup: the sidebar shows immediately from the cache, then syncs in the background. A conversation shows cached messages, then syncs.
  - Sign in: when there is no session, a "Sign in" screen runs `msteams --login`, a separate process for the webview, since gpui owns the main event loop.
  - New crate `teams-login`: the webview login, shared by the app and `probe`.
  - Dev aid: `MSTEAMS_DEBUG_OPEN=<n>` opens the n-th chat at startup, for screenshots.
- The stats bar is now its own view (`StatsView`), so its 2-second refresh no longer re-renders the whole window. Debug-build idle CPU went from 8.2 % to 3.3 %.

### Benchmarks (release build, idle with a chat open, 30 s)
| App | CPU avg / max | RAM avg / max | Processes |
|---|---|---|---|
| msteams (release, 29 MB binary) | **2.4 % / 7.3 %** | **89 MB / 101 MB** | 1 |
| official Teams, same 30 s window | 54.8 % / 61.9 % | 1639 MB / 2223 MB | 13 |

- A `sample` profile shows the app idle almost entirely in waits. The rest comes from gpui's CVDisplayLink, which wakes on every screen refresh even when idle, plus the 2-second stats refresh.
- Follow-up: pause the display link when nothing animates; this needs a change in gpui.

### Dev environment
- Santa blocked fresh build-script binaries in release builds: the transitive compiler rule loses a race with cargo running the binary straight after linking.
- Fixed by adding `AllowedPathRegex = ^/Users/seb/Syscall-Technologies/msteams-rework/target/` to the Santa standalone profile. The edited copy is `~/Downloads/santa_standalone.msteams-rework.mobileconfig`; the original is kept.

### Not yet verified (Boss)
- The Teams tab (expand a team, open a channel).
- The in-app Sign in button (only appears when logged out).
- Scroll-up loading of older history in the GUI.

### Next
- After the checks above: tick M3, then start M4 (real-time Trouter).

## 2026-10-30 (night): M2 read chat implemented (pending Boss spot-check)

### Done
- `teams-core`:
  - `csa::sidebar`: `GET {chatSvcAggAfd}/api/v3/teams/users/me` returns all teams, channels and chats in one call: 27 teams, 275 channels, 217 chats.
  - `chat::latest` and `chat::page`: chatsvc message pages.
  - `mt::fetch_short_profiles`: batches of 100.
  - `de::null_default`: Teams sends explicit `null` for normally non-null fields (`isMuted`, every field of an empty `lastMessage`), so all non-`Option` model fields map `null` to the default. There's a regression test.
- New crate `teams-store`, an SQLite cache at `~/Library/Application Support/msteams-rework/cache.sqlite`:
  - It keeps the raw JSON plus indexed keys. Messages are keyed by (conversation, id), so edits and deletes replace the row.
  - On a schema version change, it drops the tables and resyncs.
  - `sync::sync_sidebar` fetches profiles for any members not yet cached.
  - `sync::sync_messages`: the first load takes the latest 50; later calls fetch only newer messages.
  - `sync::load_older`: follows `backwardLink`.
  - 4 tests.
- probe gained `sync`, `chats [n]`, `history <n|id> [--older]`, `profile <mri…>`, `gtms [filter]` and `get <svc> <path>`.

### Protocol findings
- chatsvc `_metadata.syncState` is **not** an incremental cursor: it equals `backwardLink`. Our first version followed it and re-downloaded the whole history (493 messages).
  - Incremental sync now uses `startTime=<newest cached ms>`, then pages along `backwardLink` until no newer messages remain.
- Messages arrive newest first. `from` is a contact URL whose last path segment is the MRI. System events have type `ThreadActivity/*`.
- Channel history (`19:…@thread.tacv2`) uses the same chatsvc messages endpoint. Threaded posts and replies come back flattened. The web client's threaded view uses `csa/…/containers/{id}/posts`; to do in M5/M7.
- Untitled chats get their name from the other members' profiles (`fetchShortProfile` → `value[]`).

### Dev-environment fixes (Keychain prompts and Santa)
- Problem 1: the Keychain asked for the login password on every run after a rebuild, because ad-hoc signatures change with each build.
- Failed attempt: signing dev builds with an Apple Development identity broke Santa's transitive compiler allowlist, since the post-build rewrite changes the hash. That made it worse, so it was reverted.
- Fix (`teams-core/src/secret.rs`):
  - macOS **debug** builds store the session through `/usr/bin/security` under service `msteams-rework-dev`. The secret is hex-encoded and passed on stdin, never on the command line.
  - The item trusts that stable Apple tool, so rebuilds never prompt.
  - Release builds use `keyring` with a per-app access list.
- Result: `probe` runs take 0.04–0.06 s, and the first run after a rebuild about 1 s, which is Santa's one-time check.

### Timings (cold process, including token minting)
- `sync` (sidebar plus profiles): about 2.5 s. The first run, fetching every profile, took about 6 s.
- First load of a chat's history (50 messages): 0.8–1.3 s. An incremental check with nothing new: about 0.6 s.

### Waiting on Boss
- Spot-check `probe chats 20` and `probe history <n>` against the web client: order, names, unread markers and the last messages. Then M2 can be ticked.
- Optional cleanup:
  - delete the old Keychain item `msteams-rework`
  - remove the two Santa Signing ID rules, which are no longer needed

### Next
- M3: the gpui GUI shell (rail, list pane, conversation pane, HTML rendering).

## 2026-10-30 (evening): M1 auth spike passed (GO)

### Done
- `teams-core` now has:
  - `auth`: PKCE authorize URL for client `1fec8e78`, redirect parsing, code exchange, device-code fallback, per-audience refresh
  - `authz`: skypetoken plus `regionGtms`
  - `session`: refresh token in the macOS Keychain, service `msteams-rework`, entry `default`; access tokens cached in memory per scope, renewed 5 minutes before expiry
  - 5 unit tests, all passing
- `tools/probe`:
  - `login`: a wry/tao webview window titled "Sign in to Microsoft Teams"; intercepts the `nativeclient?code=` navigation
  - `login --device`
  - `whoami`
  - `logout`

### M1 verification
- **The native Teams client ID is accepted by our tenant.** Webview login with MFA succeeded and Conditional Access did not block it.
- `probe whoami` returned:
  - account, tenant and oid
  - a skypetoken valid for about 2 h (region `de`)
  - chat host `https://de.ng.msg.teams.microsoft.com`
  - `regionGtms` with about 120 service keys, including `calling_*`, `presenceUPS`, `middleTier`, `amsV2`, `chatSvcAggAfd` and `search`
- chatsvc accepts `Authentication: skypetoken=…`: `GET /v1/users/ME/properties` returned 200.
- The same refresh token works for other audiences (FOCI): chatsvcagg, presence and Graph tokens all minted.
- Restarting `probe whoami` restored the session from the Keychain with no new login.

### Decisions
- We wrote our own auth instead of depending on `ic3-teams`. ic3 is very new (v0.1), and full parity will need control of every request. It stays a reference.
- The login webview currently lives in `tools/probe/src/login.rs`. In M3 it moves to wherever the app needs it. gpui and tao both want the macOS main event loop, so the app will probably open it as a short-lived subprocess or through gpui's own window.

### Next
- M2: read chat. Conversation list with paging, history, CSA teams and channels, profile batch, SQLite cache.

## 2026-10-30 (later): stats bar, procstats, second HAR

### Done
- **Self-profiling status bar** (`app/src/stats.rs`): the bottom bar shows this process's CPU %, RSS and peak RSS, refreshed every 2 s. It uses `sysinfo` and works on all three platforms.
- **`scripts/procstats.py PATTERN --seconds N [--csv f]`**: sums CPU and RSS across every process whose command line matches PATTERN. CPU is calculated from changes in CPU time between samples. Use it for like-for-like comparisons:
  - official Teams: `"Microsoft Teams.app"`, which covers 13 processes, including the Edge WebView helpers and ModuleHost
  - our app: `target/release/msteams`
  - Not counted: `com.microsoft.teams2.agent` (about 10 MB, launched outside the bundle) and the Teams audio driver, which runs inside `coreaudiod`.
- `captures/teams2.har` analysed. Send, edit, delete, typing, AMS image upload and set-presence are written up in `docs/protocol.md` with identifiers replaced by placeholders. No reaction request was captured: the emoji picker opened but nothing was sent.

### Benchmarks (snapshot, not controlled)
| App | Window | CPU avg / max | RAM avg / max |
|---|---|---|---|
| official Teams, as you had it running | 20 s | 54.1 % / 64.0 % | 1161 MB / 1338 MB |
| msteams debug build, empty shell | 6 s | 2.0 % / 4.3 % | 85 MB / 90 MB |

The official Teams figure is uncontrolled: we don't know what Teams was doing (it may have been rendering activity). A proper idle benchmark is scheduled for M7.

### Answers
- The Mac is **not enrolled** in Intune or MDM, and you can still sign in to Teams. So no device-compliance Conditional Access policy applies to your account. This is good news for M1.

### Next
- M1 auth spike.

## 2026-10-30: M0 bootstrap done; first HAR analysis

### Done
- Set up a Cargo workspace with `crates/teams-core` (stub), `tools/probe` (stub) and `app` (the gpui shell). Ran `git init`; `.gitignore` excludes `target/`, `captures/`, `*.har` and `*.pcap*`.
- **M0 check:** `cargo build` passes and `target/debug/msteams` opens a window that renders text. Debug build: about 88 MB RSS, under 2 % CPU when idle.

### Toolchain gotchas (all now handled)
- `gpui-component 0.8.1` is built against the `gpui-pre =0.3.10` snapshot. It is pulled in as `gpui = { package = "gpui-pre" }`, with the platform from `gpui-pre-platform`.
- `gpui-pre` needs Rust newer than 1.94 because it uses `std::hint::cold_path`. `rust-toolchain.toml` pins **1.99.1** for this repo only.
- Xcode was missing the Metal toolchain. Fixed with `xcodebuild -downloadComponent MetalToolchain`.
- `gpui-pre-platform` needs the **`font-kit` feature**; without it no text renders at all and the window stays blank. Logging is via `env_logger`, so run with `RUST_LOG=debug` to see gpui warnings.

### Findings from `teams.har` (web client, 2026-10-30, about 100 s of activity)
- The file is **truncated**: Chrome's export ended in the middle of the JSON. 2,045 complete entries were recovered. It contains the sign-in, initial sync, opening chats and channels, and 214 websocket frames. It has **no** message send, reaction or presence change, because those were lost in the truncated part.
- Our tenant: region `de`, geo `emea` (tenant ID kept out of the repo).
- **Sign-in worked from a normal browser.** The web client uses client `5e3ce6c0-…` (an SPA client) with auth code and redirect `https://teams.cloud.microsoft/v2/authv2`. Conditional Access did not block an unmanaged browser. That is a good sign for M1, though not yet proof for the native client `1fec8e78`.
- From one refresh token, the web client mints access tokens for: `api.spaces.skype.com`, `chatsvcagg.teams.microsoft.com`, `ic3.teams.office.com`, `presence.teams.microsoft.com`, Graph, `substrate.office.com`, `outlook.office.com` (and `/search`), both SharePoint hosts, `loki.delve.office.com`, `6bc3b958-…` (meetings), `augloop`, `webshell` and `pushchannel.1drv.ms`.
- **The new web client goes through proxies on `teams.cloud.microsoft`:**
  - chat: `/api/chatsvc/{region}/v1/...` (here `de`)
  - CSA: `/api/csa/{geo}/api/v1|v3/...` (here `emea`). The teams list is at `api/v3/teams/users/me`.
  - middle tier: `/api/mt/{geo}/beta/...`, used for `users/fetch`, `fetchShortProfile`, profile pictures, and calendar via `v2.0/me/calendars/default/calendarView`.
  - presence: `/ups/{geo}/v1/...` for `getpresence`, `pubsub/subscriptions`, `me/endpoints`.
  - registrar: `/registrar/prod/V2/registrations`.
- Skypetoken: `teams.microsoft.com/api/authsvc/v1.0/authz`. Trouter: `go-eu.trouter.teams.microsoft.com/v4/c` over websocket. AMS images: `de-prod.asyncgw.teams.microsoft.com`.
- Activity, mentions, saved items and so on are **pseudo-conversations** in chatsvc: `48:notifications`, `48:mentions`, `48:saved`, `48:calllogs`, `48:threads`, `48:annotations`, `48:notes`, `48:starred`, `48:tagmentions`. That makes the activity feed and call history straightforward.
- Telemetry that **we will not send**: `*.events.data.microsoft.com`, `admin.microsoft.com/api/instrument`, `reportbssotelemetry`.

### Next
- M1 auth spike:
  - wry webview login with the native client `1fec8e78`, refresh token stored in the Keychain
  - authz, then `probe whoami`
  - the test of whether CA allows the native client ID

### Waiting on Boss
- Resolved: HAR re-captured as `captures/teams2.har`; device is not enrolled.

## 2026-11-23: window dragging works again (main and call window)

- **Never worked since applelook (5e6e2e0):** the main and call windows set `app_owns_titlebar_drag`, so gpui reports the whole view as opaque title-bar content (`_opaqueRectForWindowMoveWhenInTitlebar`). On macOS 27 that makes `performWindowDragWithEvent:` (gpui's `start_window_move`, used by `shell::drag_area`) a no-op everywhere in the window: "Window move completed without beginning". Not the viewer occluder, not the two drawables, not the call window or the search field.
- **Proof (Boss dragging bare AppKit test windows by hand, `target/tmp/memfix/ctl*.swift`):** a window calling `performDrag` on mouse down moves; the same window plus that override doesn't; turning the override off just for the drag (during the call, or for 0.5 s) doesn't help either.
- **Fix:** drop `app_owns_titlebar_drag` from both windows. The transparent title bar strip (top ~28 pt) now drags natively (with edge tiling), and the rest of the 52 pt toolbar and the full-window pages' strip drag through `drag_area`'s `start_window_move`. The Settings window already had a normal title bar.
- **Verified (own debug instance, scripted CGEvents, window frame from CGWindowList):** a drag in the top strip moved the window by 120×60 and back; a double click in the strip and in the lower toolbar each zoom once (no double toggle) and restore; clicking the Search field and the new-section button in the strip still works without moving the window. Scripted events can't drive `performWindowDragWithEvent:` (it needs a real mouse), so the lower toolbar drag is covered by Boss's hand test of the bare window only.
- **Verified by Boss by hand (optimized build of 3072d96):** dragging the top strip and the lower toolbar, double-click zoom, and clicks in the strip all work.
- **Not verified:** the call window and pre-join pages (no call joined; same code).


## 2026-11-25: Sent / Seen status icons like Teams (readrcpt)

- **What:** our messages in chats get Teams' status mark at the row's right edge, level with its last line, in the accent colour: an eye ("Seen", or "Seen by everyone" in a group) on the newest of ours that every other member has read, and a circled check ("Sent") on our newest message while it is unread. It replaces the old "Seen / Seen by N" text under our newest message, and its slide animation. Pure logic: `status_marks` in `app/src/conversation.rs`; worked out when the rows or horizons change, not per frame.
- **Rules kept:** chats only, not channels; only "Sent" above 20 members, or when read receipts are off by tenant policy (`readReceiptsEnabledType: None`) or, under `UserPreference`, by the user's own `readReceiptsEnabled` (`funstuff::Policy::read_receipts`; docs/protocol.md).
- **Live:** the `ThreadActivity/MemberConsumptionHorizonUpdate` push, dropped before, now re-fetches the open chat's horizons at once. The 20 s re-fetch while in front stays: a push for someone else's read wasn't observed.
- **Verified** (debug build, private instance, Boss's account): the 1:1 from Boss's screenshot shows the eye on the 17:45 message and the check on "thanks", like Teams (`target/tmp/readrcpt/parley-1to1.png` next to `teams-ref.png`); in Notes to self, a message sent by the probe appeared with the check, which moved off the older one without reopening (`notes-0-crop.png` → `notes-1-crop.png`; the test message was deleted).
- **Not verified:** the eye moving when the other person reads (nobody read during the test), the tooltips on screen, group chats, the receipts-off path. **Not done:** a "Sending" circle: Parley has no local echo, a message only shows once the server has it, so there is nothing to put the circle on. Failed sends unchanged.
