# Rename plan: msteams-rework → Parley (for later)

Status: in-repo part done 2026-11-05 (rename branch; bundle id `rs.parley.app`; see progress.md). Left: the GitHub repo, the local folder, the Orca workspace and Santa (Boss and the coordinator). Boss's decision: the app is **Parley**, the repo is `parley` in Boss's GitHub org, and the website is probably `parley.rs`. That domain looked free on 2026-11-04 (no NS record) and must be confirmed at a registrar.

Do the rename in one dedicated worker, at a quiet moment: no other worker running, everything merged into `dev`.

## What changes

| Area | Today | After | Notes |
|---|---|---|---|
| App binary / package | `app/Cargo.toml` `name = "msteams"` | `parley` | `cargo run -p parley`, `target/*/parley` |
| Bundle | `scripts/bundle-macos.sh`: `msteams.app`, `CFBundleName`/`DisplayName`/`Executable` = `msteams` | `Parley.app`, `Parley`, executable `parley` | Add an app icon at the same time if wanted |
| Bundle id / app identity | `dev.msteams-rework.app` (`bundle-macos.sh`, `app/src/main.rs` `set_app_identity`) | e.g. `rs.parley.app` (Boss to pick) | **macOS treats this as a new app**: the notification permission is asked again, and Login Items and Dock pins must be redone |
| Keychain service | `crates/teams-core/src/secret.rs`: `msteams-rework` / `msteams-rework-dev` | `parley` / `parley-dev` | **Migrate:** on first start, if the new item is missing, read the old one, write the new one, delete the old one. Otherwise Boss must sign in again (MFA). |
| SQLite cache | `crates/teams-store/src/lib.rs`: `~/Library/Application Support/msteams-rework/cache.sqlite` | `…/Parley/cache.sqlite` | Migrate by moving the folder on first start; it is only a cache, so falling back to a re-sync is acceptable |
| Avatar cache | `app/src/backend.rs`: `~/Library/Caches/msteams-rework/avatars` | `…/Parley/avatars` | Just a cache, no migration needed |
| Settings | Wherever `app/src/settings.rs` stores them (check the path) | Same move as the cache | Must be migrated, so theme, layout and devices are kept |
| Sent to Microsoft | User-Agent `msteams-rework/<ver>` (`teams-core/src/session.rs`); DTLS cert CN `msteams-rework` (`calling.rs`); Meet now title `msteams-rework probe` (`tools/probe`) | `parley/<ver>`, `parley`, `Parley test` | These are visible to the tenant/Microsoft; keep them neutral |
| Dev env vars | `PARLEY_DEBUG_*` (OPEN, THEME, LAYOUT, EMOJI, CLICKS, NOTIFY, IMAGE) | `PARLEY_DEBUG_*` | Dev only: rename outright and update docs and worker specs |
| Scripts / docs | `scripts/procstats.py`, `progress.md`, `plan.md`, `docs/*.md`, `CLAUDE.md` | Update the paths and names | Leave the history entries in progress.md alone |
| Internal crates | `teams-core`, `teams-store`, `teams-login`, `teams-media` | **Keep.** They describe the Teams protocol, not the app. | The crates.io name `parley` belongs to linebender's text layout library; we never publish under it |

## Outside the repo

- **GitHub:** create `<org>/parley` and push. Don't rename the local folder while Orca worktrees exist.
- **Orca workspace:** `/Users/seb/orca/workspaces/msteams-rework/` and its worktrees. Re-create the workspace for the new repo path once no worker is running.
- **Santa:** the allowlist regex `^/Users/seb/Syscall-Technologies/msteams-rework/target/` must follow the new path, or be re-added.
- **Claude memory and project settings** are keyed by the project path: copy `memory/` to the new project's folder.
- **Captures folder** `/Users/seb/Syscall-Technologies/msteams-rework/captures/` (gitignored HARs): move it along with the repo, and update the paths in the worker specs' common context.
- **Graphify:** run `graphify update .` after the rename.

## Order

1. In one worker:
   - code and bundle renames;
   - Keychain, cache and settings migration, with a unit test for the migration decision logic;
   - env vars and docs.
2. Verify:
   - a fresh build;
   - the first start migrates the old session, so no sign-in is needed;
   - chats load from the moved cache;
   - settings are kept;
   - after quitting and starting again, the old Keychain item and folders are gone.
3. Boss: allow notifications again, and re-pin the app to the Dock.
4. Repo, GitHub, Orca workspace and Santa moves (coordinator plus Boss).
5. Optionally, after a few weeks, remove the migration code.

## Name, tagline and description (Boss, 2026-11-04)

The rename worker uses these for the README, the About screen, the splash line and `parley.rs`.

- **Name:** Parley. This refers to "I invoke the right of parley!" in Pirates of the Caribbean. Never put "Teams" in the name (trademark: ArmCord was forced to rename to Legcord).
- **Tagline:** *A fast, native client for Microsoft Teams.*
- **Splash / About line:** *Invoke the right of parley.*
- **Alternatives kept for later:**
  - "Microsoft Teams, without the weight."
  - "Talk to your mates, not your fans." (MATES is an anagram of TEAMS.)
  - "Everything Teams does. A fraction of what Teams costs your Mac."
- **Short description** (repo, store subtitle, website header):
  > Parley is a native Microsoft Teams client written in Rust. Chat, channels, calendar, calls and meetings, with screen sharing that doesn't melt your laptop.
- **Long description** (README / website intro):
  > **Parley** is a fast, native client for Microsoft Teams, written in Rust.
  >
  > It speaks the same protocol as the official app: chats, channels, threads, reactions, files, Activity, calendar, presence, and now calls and meetings. It does all that without a browser engine underneath. It starts instantly, idles at a few percent CPU and uses a fraction of the memory. On macOS, screen sharing goes through ScreenCaptureKit and hardware video encoding, so presenting doesn't spin up your fans.
  >
  > Sign in with your normal work account, MFA included. Your session stays in the system Keychain.
  >
  > *The code is more what you'd call guidelines than actual rules.*
  >
  > Parley is an independent project, not affiliated with or endorsed by Microsoft. Microsoft Teams is a trademark of Microsoft Corporation.
- **Keep the disclaimer** wherever the name appears publicly.
- **After M12,** replace the generic claims with measured numbers, for example the CPU while screen sharing compared with official Teams.
