# Progress log

Newest first. Every session ends with an entry here. Milestone checkboxes are in `plan.md`.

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
