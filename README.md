# Parley

*A fast, native client for Microsoft Teams.*

**Parley** is a fast, native client for Microsoft Teams, written in Rust.

It speaks the same protocol as the official app: chats, channels, threads, reactions, files, Activity, calendar, presence, and now calls and meetings. It does all that without a browser engine underneath. It starts instantly, idles at a few percent CPU and uses a fraction of the memory. On macOS, screen sharing goes through ScreenCaptureKit and hardware video encoding, so presenting doesn't spin up your fans.

Sign in with your normal work account, MFA included. Your session stays in the system Keychain.

*The code is more what you'd call guidelines than actual rules.*

## Run

- `cargo run -p parley --release`
- Or as a macOS app (needed for notifications): `scripts/bundle-macos.sh release && open target/release/Parley.app`
- Protocol CLI: `cargo run -p probe -- <cmd>` (see `tools/probe/src/main.rs`)

Progress and the code map are in `progress.md`, the milestones in `plan.md`, the endpoints in `docs/protocol.md`.

---

Parley is an independent project, not affiliated with or endorsed by Microsoft. Microsoft Teams is a trademark of Microsoft Corporation.
