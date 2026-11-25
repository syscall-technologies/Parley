<div align="center">

<img src="app/assets/parley-icon.svg" width="112" alt="Parley">

# Parley

**A fast, native client for Microsoft Teams.**

[![macOS 13+](https://img.shields.io/badge/macOS-13%2B-000000?logo=apple&logoColor=white)](#requirements)
[![Rust 1.99](https://img.shields.io/badge/rust-1.99-orange?logo=rust)](rust-toolchain.toml)
[![UI: gpui](https://img.shields.io/badge/UI-gpui-6E44FF)](https://github.com/zed-industries/zed/tree/main/crates/gpui)
[![No Electron](https://img.shields.io/badge/Electron-none-brightgreen)](#why-parley)

</div>

---

Parley speaks the same protocol as the official app: chats, channels, threads, reactions, files, Activity, calendar, presence, calls and meetings. It does all that without a browser engine underneath. It starts instantly, idles at a few percent CPU and uses a fraction of the memory.

Sign in with your normal work account, MFA included. Your session stays in the system Keychain.

*The code is more what you'd call guidelines than actual rules.*

## Why Parley

- ⚡ **Native.** Rust and [gpui](https://github.com/zed-industries/zed/tree/main/crates/gpui), GPU-rendered. No Electron, no WebView2, no browser tabs pretending to be an app.
- 🪶 **Light.** A few percent CPU at idle and a few hundred MB in a call, where the official client takes a gigabyte.
- 🖥️ **Calls that don't spin up your fans.** Screen sharing goes through ScreenCaptureKit and VideoToolbox hardware encoding. Camera in and out, raise hand, reactions and in-call chat.
- 💬 **Familiar.** Same layout as Teams: chat list with sections and unread markers, channel threads, quotes, code blocks, Adaptive Cards, emoji and reactions, Teams links that open in the app.
- 🔒 **Yours.** No telemetry. Optional echo cancellation and noise suppression run locally.

## Requirements

- macOS 13 or later (Apple Silicon tested)
- A Microsoft Teams work or school account
- To build: Rust (pinned in [`rust-toolchain.toml`](rust-toolchain.toml)) and Xcode with the Metal toolchain (`xcodebuild -downloadComponent MetalToolchain`)

Linux works for chat (see [Linux](#linux)); calls on Linux and Windows come later.

## Run

```sh
scripts/bundle-macos.sh release
open target/release/Parley.app
```

The app bundle is needed for notifications, the menu bar icon and the camera, microphone and screen recording permissions.

<details>
<summary>Run without the bundle</summary>

```sh
cargo run -p parley --release
```

</details>

## Linux

Chat and calls work on Linux: sign-in, chats, notifications, the tray icon, and in calls audio with echo cancellation, cameras both ways, and screen sharing both ways. Screen sharing needs an X11 session for now (on Wayland, only receiving works). Video is encoded on the GPU with VA-API where the driver can (Intel, AMD), in software (OpenH264) elsewhere; libva is loaded at run time, so Parley starts without it. Tested on Ubuntu 24.04 (GNOME on X11, ThinkPad X270, Intel HD 520).

```sh
sudo apt install -y build-essential pkg-config cmake clang libssl-dev libasound2-dev libopus-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev mesa-vulkan-drivers \
  libx11-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libzstd-dev libxdo-dev \
  libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
  libpipewire-0.3-dev libspa-0.2-dev libclang-dev libva-dev libturbojpeg0-dev
curl -sSf https://sh.rustup.rs | sh   # the toolchain in rust-toolchain.toml installs on first build
export OPUS_LIB_DIR=/usr/lib/x86_64-linux-gnu   # overrides the Homebrew path in .cargo/config.toml
cargo run -p parley --release
```

To install it for your user, with a menu entry, its icon, and notifications under its name:

```sh
scripts/bundle-linux.sh        # target/release/parley-linux-x86_64.tar.gz
target/release/parley-linux-x86_64/install.sh   # into ~/.local; uninstall.sh removes it
```

The sign-in window is WebKitGTK. The session is stored in the desktop keyring (Secret Service, e.g. GNOME Keyring). The tray icon needs a StatusNotifierItem host: Ubuntu's AppIndicator extension, KDE, or most panels.

## Good to know

> [!NOTE]
> Zoom with <kbd>⌘</kbd> <kbd>+</kbd> / <kbd>⌘</kbd> <kbd>−</kbd> / <kbd>⌘</kbd> <kbd>0</kbd>. Closing the window keeps Parley in the menu bar. Quit with <kbd>⌘</kbd> <kbd>Q</kbd>.

> [!WARNING]
> Parley uses Teams' internal APIs, the same ones the official client uses. Microsoft can change them at any time, and your organisation's policies still apply.

## Hacking

| Path | What |
|------|------|
| [`app/`](app) | The gpui app: shell, chat list, conversation, calls, calendar, settings |
| [`crates/teams-core`](crates/teams-core) | Protocol: auth, chats, channels, presence, calling signalling |
| [`crates/teams-media`](crates/teams-media) | Media: WebRTC, audio, camera, screen capture, H.264 |
| [`crates/teams-store`](crates/teams-store) | SQLite cache and sync |
| [`crates/teams-login`](crates/teams-login) | Sign-in window |
| [`tools/probe`](tools/probe) | Protocol CLI: `cargo run -p probe -- <cmd>` |
| [`docs/protocol.md`](docs/protocol.md) | Every endpoint we use, as observed |
| [`docs/calling.md`](docs/calling.md) | How calls, meetings and screen sharing work |
| [`progress.md`](progress.md) · [`plan.md`](plan.md) | Dated progress log and milestones |

```sh
cargo test --workspace
```

App icons are generated from [`app/assets/parley-icon.svg`](app/assets/parley-icon.svg) with `scripts/make-icons.sh` (see [`docs/assets.md`](docs/assets.md)).

---

<sub>Parley is an independent project, not affiliated with or endorsed by Microsoft. Microsoft Teams is a trademark of Microsoft Corporation.</sub>
