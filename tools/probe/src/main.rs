//! Exercises teams-core against a real account, without the GUI.
//!
//!     probe login [--device]   sign in (webview, or device code)
//!     probe whoami             show account, skypetoken and service hosts
//!     probe logout             forget the stored session
//!     probe migrate [--dry-run]   the msteams-rework → Parley migration (run at every start anyway);
//!                                 --dry-run only says what it would do, and skips the one at start
//!     probe gtms [filter]      print regionGtms service hosts
//!     probe get <svc> <path>   raw authenticated GET (svc: chat | csa | mt | graph | url | ams)
//!     probe profile <mri>...   fetch short profiles
//!     probe send <conv> <text>  send a plain-text message (use 48:notes to message yourself)
//!     probe act <conv> <edit|delete|react|unreact|read|typing|quote> <msgid> [text|key]
//!     probe sendimg <conv> <png>  upload an inline image and send it
//!     probe sendfile <conv> <path>  upload a file to OneDrive "Microsoft Teams Chat Files", share it, send it
//!     probe delfile <drive> <item>  delete an uploaded file (test cleanup), then check it's gone
//!     probe presence [<status>|reset]  show own presence, or set it (Available, Busy, DoNotDisturb, BeRightBack, Away, Offline)
//!     probe search <query>     search messages and people
//!     probe manage <conv> <pin|unpin|mute|unmute>   chat management (personal settings)
//!     probe sections-delete <name>     delete a section by name
//!     probe sections-selftest <conv> <conv>   create/rename/add/reorder/delete a throwaway section
//!     probe nss-selftest <team> <channel>   set a channel to Feed, read back, restore
//!     probe listen [secs]      print real-time Trouter events
//!     probe call meetnow [secs] [--audio|--tone]   join the dev Meet now (nobody invited), toggle mute, leave;
//!                                 its join info: $PARLEY_DEV_MEETING, else ~/Library/Application Support/
//!                                 Parley/dev-meeting.json (else the old target/tmp/m11-meeting.json).
//!                                 Refuses when there is none, unless --create-new; --print-only shows the file
//!     probe call dev-meeting-restore [--out <path>]  rebuild that file from the existing "msteams-rework dev
//!                                 meeting" chat (read-only GETs; default path as above)
//!     probe call meetnow [secs] --share <display|title> [--res 1080p|1440p|native] [--fps 15|30|60]
//!                                 also share the main display, the window whose title contains <title>,
//!                                 or `synthetic` (a moving 1640×1080 texture, no display needed)
//!                                 (M12), stop 12 s before leaving; --res/--fps raise the caps (default
//!                                 1080p, 30 fps, like Teams); secs must come before them; --shares N
//!                                 shares N times with an 8 s pause after each (stop → start cycles)
//!     probe call meetnow [secs] --camera [N]   also send our camera on mid 1, always the synthetic test
//!                                 pattern (never the real camera), N on → off cycles (default 1)
//!     probe call meetnow [secs] --watch        also receive video (§16): subscribe to every other endpoint's
//!                                 camera and share, print decode counters; PROBE_VIDEO_DUMP=<dir> saves the
//!                                 last frame of each line as a luma PGM every 10 s and at the end (combine with --share);
//!                                 PROBE_KEEP_SHARE=1 stays subscribed to a share that stops (a viewer that missed the stop)
//!     probe call meetnow [secs] --hand-react   also raise hand (4 s), react like (7 s) and heart (9 s), lower
//!                                 hand (14 s): a second endpoint for the app's hands and reactions
//!     probe call meetnow [secs] --mute-for N   mute the media (nothing sent) and the endpoint 5 s after
//!                                 acceptance, unmute N s later (with --tone: a muted-gap test)
//!     probe call echo [secs] [--audio|--tone]      echo test call, hang up after secs (default 30, max 120)
//!     probe share-bench <display|title> [secs] [--bitrate bps] [--ramp] [--dump file.h264] [--res ..] [--fps ..]
//!                                 capture + encode + packetize locally, no network (M12 CPU/energy
//!                                 baseline); bitrate fixed (default the ceiling for the caps); --ramp starts
//!                                 at the call's start target for 3 s like a live share; --dump writes the
//!                                 stream as Annex B (ffmpeg); --res/--fps as for `call meetnow`
//!                                 audio: silence out by default; --tone sends a 440 Hz tone and decodes
//!                                 the bot (nothing played); --audio sends the mic and plays to the speaker
//!                                 (--audio with --aec / --ns: echo cancellation / noise suppression)
//!     probe audio-devices         list input and output devices, play 1 s of silence on the default speaker
//!     probe audio-bench [secs] [--play tone|noise|none] [--aec] [--ns] [--toggle] [--mic id] [--speaker id]
//!                                 no call: plays through the call pipeline, prints the mic's level per second
//!     probe sync               refresh sidebar (teams, channels, chats) + profiles into the cache
//!     probe chats [n]          list cached chats, most recent first (* = unread)
//!     probe history <n|id> [--older]   sync and print a conversation (n = index from `chats`)

use std::time::Instant;

use teams_core::auth::{self, Pkce, Redirect};
use teams_core::session::{Session, http_client};
use teams_core::csa::Chat;
use teams_core::{Error, Result, funstuff};
use teams_store::{Store, sync};

fn main() {
    // The VA-API test encode's child process: this executable again, gone before anything starts.
    #[cfg(target_os = "linux")]
    teams_media::va_probe_child();
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry_run = args.first().is_some_and(|a| a == "migrate") && args.get(1).is_some_and(|a| a == "--dry-run");
    let migration = teams_core::migrate::run(&teams_core::migrate::Plan::real(), dry_run);
    if args.first().is_some_and(|a| a == "migrate") {
        migration.iter().for_each(|l| println!("{l}"));
        return;
    }
    for l in migration.iter().filter(|l| ["moved", "deleted", "failed"].iter().any(|w| l.contains(w))) {
        eprintln!("rename migration: {l}");
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let res = match args.first().map(String::as_str) {
        Some("login") if args.get(1).is_some_and(|a| a == "--device") => rt.block_on(device_login()),
        // The webview must run on the main thread, outside the tokio runtime.
        Some("login") => webview_login(&rt),
        Some("whoami") => rt.block_on(whoami()),
        Some("logout") => Session::logout().map(|()| println!("logged out")),
        Some("gtms") => rt.block_on(gtms(args.get(1).map(String::as_str).unwrap_or(""))),
        Some("sync") => rt.block_on(sync()),
        Some("send") if args.len() == 3 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            let html = format!("<p>{}</p>", args[2].replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
            let out = teams_core::chat::Outgoing { html, ..Default::default() };
            let id = teams_core::chat::send(&session, &args[1], &out).await?;
            println!("sent, id {id}");
            Ok(())
        }),
        Some("act") if args.len() >= 4 => rt.block_on(act(&args[1], &args[2], &args[3], args.get(4).map(String::as_str))),
        Some("sendimg") if args.len() == 3 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            let bytes = std::fs::read(&args[2]).map_err(|e| Error::Other(e.to_string()))?;
            let img = teams_core::ams::upload_image(&session, &args[1], bytes, "image.png").await?;
            let out = teams_core::chat::Outgoing {
                html: teams_core::ams::image_html(&img, 200, 100),
                ams_refs: vec![img.id.clone()],
                ..Default::default()
            };
            let id = teams_core::chat::send(&session, &args[1], &out).await?;
            println!("uploaded {} and sent, id {id}", img.id);
            Ok(())
        }),
        Some("sendfile") if args.len() == 3 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            let bytes = std::fs::read(&args[2]).map_err(|e| Error::Other(e.to_string()))?;
            let name = std::path::Path::new(&args[2]).file_name().and_then(|n| n.to_str()).unwrap_or("file");
            let file = teams_core::teams::upload(&session, &teams_core::teams::UploadTo::Chat, name, bytes).await?;
            let link = teams_core::teams::share_with(&session, &file, &[]).await?;
            let out = teams_core::chat::Outgoing { files: vec![teams_core::teams::file_entry(&file, Some(&link))], ..Default::default() };
            let id = teams_core::chat::send(&session, &args[1], &out).await?;
            let drive = file.parent_reference.and_then(|p| p.drive_id).unwrap_or_default();
            println!("uploaded {} (drive {drive} item {}) link {} and sent, id {id}", file.name, file.id, link.link.web_url);
            Ok(())
        }),
        Some("delfile") if args.len() == 3 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            teams_core::teams::delete_item(&session, &args[1], &args[2]).await?;
            match teams_core::teams::download(&session, &args[1], &args[2]).await {
                Err(Error::Status(_, 404, _)) => println!("deleted, now 404"),
                other => println!("deleted, but a GET gives {:?}", other.map(|b| b.len())),
            }
            Ok(())
        }),
        Some("presence") => rt.block_on(presence_cmd(args.get(1).map(String::as_str))),
        Some("search") if args.len() >= 2 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            let q = args[1..].join(" ");
            for p in teams_core::search::people(&session, &q, 5).await? {
                println!("person  {} <{}>", p.name, p.email);
            }
            for f in teams_core::search::files(&session, &q, 3).await? {
                println!("file    {} | {} | {}", f.name, f.file_type, f.location);
            }
            for m in teams_core::search::messages(&session, &q, 5).await? {
                println!("message {} | hl={} | {:.70}", m.sent.get(..16).unwrap_or(""), m.highlights.len(), m.preview);
            }
            Ok(())
        }),
        Some("manage") if args.len() == 3 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            let conv = &args[1];
            match args[2].as_str() {
                "pin" | "unpin" => {
                    let sb = teams_core::csa::sidebar(&session).await?;
                    let folders = sb.conversation_folders.ok_or(Error::Other("no folders".into()))?;
                    teams_core::csa::set_pinned(&session, &folders, conv, args[2] == "pin").await?;
                }
                "mute" => teams_core::chat::set_muted(&session, conv, true).await?,
                "unmute" => teams_core::chat::set_muted(&session, conv, false).await?,
                "hide" => teams_core::chat::set_hidden(&session, conv, true).await?,
                "unhide" => teams_core::chat::set_hidden(&session, conv, false).await?,
                other => return Err(Error::Other(format!("unknown action {other}"))),
            }
            let sb = teams_core::csa::sidebar(&session).await?;
            let pinned = sb.favorites().iter().any(|i| &i.conversation_id == conv);
            let muted = sb.chats.iter().find(|c| &c.id == conv).map(|c| c.is_muted);
            println!("{} ok -> pinned={pinned} muted={muted:?}", args[2]);
            Ok(())
        }),
        Some("sections-delete") if args.len() == 2 => rt.block_on(async {
            use teams_core::csa;
            let session = Session::restore(http_client())?;
            let f = csa::sidebar(&session).await?.conversation_folders.ok_or(Error::Other("no folders".into()))?;
            let folder = f.conversation_folders.iter().find(|x| x.name == args[1]).ok_or(Error::Other("no such section".into()))?;
            csa::delete_folder(&session, &f, &folder.id).await?;
            let after = csa::sidebar(&session).await?.conversation_folders.unwrap_or_default();
            println!("deleted; sections now: {:?}", after.conversation_folders.iter().map(|x| x.name.as_str()).collect::<Vec<_>>());
            Ok(())
        }),
        Some("sections-selftest") if args.len() == 3 => rt.block_on(async {
            use teams_core::csa;
            let session = Session::restore(http_client())?;
            let names = |f: &csa::ConversationFolders| {
                f.live().map(|x| format!("{}({})", x.name, x.conversation_folder_items.len())).collect::<Vec<_>>().join(", ")
            };
            let mut f = csa::sidebar(&session).await?.conversation_folders.ok_or(Error::Other("no folders".into()))?;
            println!("before:    {}", names(&f));
            let u = csa::add_folder(&session, &f, "parley-test").await?;
            f.merge(u);
            let id = f.live().find(|x| x.name == "parley-test").map(|x| x.id.clone()).ok_or(Error::Other("not created".into()))?;
            let result: Result<()> = async {
                let u = csa::rename_folder(&session, &f, &id, "parley-test2").await?;
                f.merge(u);
                for conv in &args[1..3] {
                    let u = csa::move_item(&session, &f, conv, None, Some(&id)).await?;
                    f.merge(u);
                }
                println!("filled:    {}", names(&f));
                let order: Vec<String> = f.live().find(|x| x.id == id).unwrap().conversation_folder_items.iter().rev().map(|i| i.conversation_id.clone()).collect();
                let u = csa::reorder_folder(&session, &f, &id, &order).await?;
                f.merge(u);
                let now: Vec<String> = f.live().find(|x| x.id == id).unwrap().conversation_folder_items.iter().map(|i| i.conversation_id.clone()).collect();
                println!("reordered: {}", if now == order { "ok" } else { "MISMATCH" });
                let u = csa::set_folder_expanded(&session, &f, &id, false).await?;
                f.merge(u);
                println!("collapsed: {:?}", f.live().find(|x| x.id == id).and_then(|x| x.is_expanded));
                Ok(())
            }
            .await;
            // Always clean up the throwaway section.
            let u = csa::delete_folder(&session, &f, &id).await?;
            f.merge(u);
            println!("after:     {}", names(&f));
            result
        }),
        Some("nss-selftest") if args.len() == 3 => rt.block_on(async {
            use teams_core::notifications::{self as n, ChannelNotifications, Delivery};
            let session = Session::restore(http_client())?;
            let before = n::get_channel(&session, &args[1], &args[2]).await?;
            println!("before: {before:?}");
            n::set_channel(&session, &args[1], &args[2], &ChannelNotifications { all_new_posts: Delivery::Feed, ..before.clone() }).await?;
            println!("set:    {:?}", n::get_channel(&session, &args[1], &args[2]).await?);
            n::set_channel(&session, &args[1], &args[2], &before).await?;
            println!("restored: {:?}", n::get_channel(&session, &args[1], &args[2]).await?);
            Ok(())
        }),
        Some("call") if matches!(args.get(1).map(String::as_str), Some("meetnow" | "echo")) => {
            use teams_media::audio::{AudioConfig, Sink, Source};
            let processing = processing(&args);
            let audio = if args.iter().any(|a| a == "--audio") {
                AudioConfig { source: Source::Mic(None), sink: Sink::Speaker(None), processing }
            } else if args.iter().any(|a| a == "--tone") {
                AudioConfig { source: Source::Tone, sink: Sink::Discard, processing }
            } else {
                AudioConfig::default()
            };
            let share = args.iter().position(|a| a == "--share").map(|i| args.get(i + 1).cloned().unwrap_or_default());
            let secs = args[2..].iter().find_map(|s| s.parse().ok()).unwrap_or(30);
            let file = teams_core::calling::dev_meeting_file();
            if args[1] == "meetnow" && args.iter().any(|a| a == "--print-only") {
                // Which dev meeting a run would join; no network.
                match std::fs::read_to_string(&file) {
                    Ok(text) => println!("would rejoin the dev meeting from {}:\n{text}", file.display()),
                    Err(e) => println!("{}: {e}", file.display()),
                }
                return;
            }
            // Boss (2026-11-04): no new Meet now meetings (each one leaves a chat). Rejoin only.
            if args[1] == "meetnow" && !file.exists() && !args.iter().any(|a| a == "--create-new") {
                eprintln!("error: no dev meeting file at {}; run `probe call dev-meeting-restore` to rebuild it \
                    from the existing \"{}\" chat (or pass --create-new to create another Meet now)",
                    file.display(), teams_core::calling::DEV_MEETING_TOPIC);
                std::process::exit(1);
            }
            let camera = args.iter().position(|a| a == "--camera").map(|i| args.get(i + 1).and_then(|n| n.parse().ok()).unwrap_or(1u64).clamp(1, 5));
            WATCH.store(args.iter().any(|a| a == "--watch"), std::sync::atomic::Ordering::Relaxed);
            HAND_REACT.store(args.iter().any(|a| a == "--hand-react"), std::sync::atomic::Ordering::Relaxed);
            let mute_for = args.iter().position(|a| a == "--mute-for").and_then(|i| args.get(i + 1)?.parse().ok());
            MUTE_FOR.store(mute_for.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
            rt.block_on(call(&args[1], secs, audio, share.map(|s| (s, share_quality(&args), share_count(&args))), camera.unwrap_or(0)))
        }
        Some("call") if args.get(1).is_some_and(|a| a == "dev-meeting-restore") => {
            let out = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1));
            rt.block_on(restore_dev_meeting(out.map_or_else(teams_core::calling::dev_meeting_path, Into::into)))
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Some("share-bench") if args.len() >= 2 => {
            let secs = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20u64);
            let bitrate = args.iter().position(|a| a == "--bitrate").and_then(|i| args.get(i + 1)?.parse().ok());
            let dump = args.iter().position(|a| a == "--dump").and_then(|i| args.get(i + 1));
            share_bench(&args[1], secs, bitrate, share_quality(&args), args.iter().any(|a| a == "--ramp"), dump.map(String::as_str))
        }
        Some("audio-bench") => audio_bench(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10u64), &args),
        Some("audio-devices") => {
            for (what, list) in [("input", teams_media::audio::input_devices()), ("output", teams_media::audio::output_devices())] {
                for d in list {
                    println!("{what:6} {} {}  ({})", if d.is_default { "*" } else { " " }, d.name, d.id);
                }
            }
            // Opens the default speaker and plays 1 s of silence through the call pipeline.
            use teams_media::audio::{AudioConfig, Pipeline, Sink, Source};
            let config = AudioConfig { source: Source::Silence, sink: Sink::Speaker(None), ..Default::default() };
            Pipeline::new(&config, Default::default()).map_err(Error::Other).map(|(mut p, errors)| {
                let start = Instant::now();
                for i in 1..=50 {
                    p.playout();
                    std::thread::sleep((start + std::time::Duration::from_millis(20 * i)).saturating_duration_since(Instant::now()));
                }
                println!("speaker check: errors {errors:?}, underruns {}", p.take_stats().underruns);
            })
        }
        Some("listen") => rt.block_on(listen(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60))),
        Some("chats") => chats(args.get(1).and_then(|n| n.parse().ok()).unwrap_or(30)),
        Some("history") if args.len() >= 2 => rt.block_on(history(&args[1], args.get(2).is_some_and(|a| a == "--older"))),
        Some("profile") => rt.block_on(profiles(&args[1..])),
        Some("get") if args.len() == 3 => rt.block_on(raw_get(&args[1], &args[2])),
        Some("policy") => rt.block_on(async { Ok(println!("{:?}", funstuff::policy(&Session::restore(http_client())?).await?)) }),
        Some("gifs") if args.len() == 2 => rt.block_on(async {
            for g in funstuff::search_gifs(&Session::restore(http_client())?, &args[1], "g").await? {
                println!("{}x{} {} {}", g.width, g.height, g.title, g.url);
            }
            Ok(())
        }),
        // sendfun gif <query> | sticker <id>: posts the first GIF found, or a sticker, into 48:notes only.
        Some("sendfun") if args.len() == 3 => rt.block_on(async {
            let session = Session::restore(http_client())?;
            let html = match args[1].as_str() {
                "gif" => {
                    let gifs = funstuff::search_gifs(&session, &args[2], "g").await?;
                    funstuff::gif_html(gifs.first().ok_or(Error::Other("no GIF found".into()))?)
                }
                _ => funstuff::stickers().into_iter().find(|s| s.id == args[2]).ok_or(Error::Other("no such sticker".into()))?.html(),
            };
            let id = teams_core::chat::send(&session, "48:notes", &teams_core::chat::Outgoing { html, ..Default::default() }).await?;
            Ok(println!("sent, id {id}"))
        }),
        // translate <conv> <message id> [<team id> <post id>]: chat route, or the channel route with both.
        Some("translate") if args.len() == 3 || args.len() == 5 => rt.block_on(async {
            let place = match args.get(3) {
                Some(team) => funstuff::Place::Channel { team_id: team, channel_id: &args[1], root: &args[4] },
                None => funstuff::Place::Chat { conversation_id: &args[1] },
            };
            Ok(println!("{:?}", funstuff::translate(&Session::restore(http_client())?, place, &args[2], "en").await?))
        }),
        _ => {
            eprintln!("usage: probe login [--device] | whoami | logout | gtms | get | profile | sync | chats [n] | history <n|id> [--older]");
            std::process::exit(2);
        }
    };
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn webview_login(rt: &tokio::runtime::Runtime) -> Result<()> {
    let pkce = Pkce::new();
    let code = match teams_login::webview_login(&auth::authorize_url(&pkce)) {
        Some(Redirect::Code(code)) => code,
        Some(Redirect::Error(e)) => return Err(e),
        None => return Err(Error::Other("login window closed".into())),
    };
    let http = http_client();
    let grant = rt.block_on(auth::exchange_code(&http, &code, &pkce))?;
    let session = Session::from_grant(http, grant)?;
    rt.block_on(print_whoami(&session))
}

async fn device_login() -> Result<()> {
    let http = http_client();
    let dc = auth::device_code_start(&http).await?;
    println!("{}", dc.message);
    let grant = auth::device_code_poll(&http, &dc).await?;
    let session = Session::from_grant(http, grant)?;
    print_whoami(&session).await
}

async fn whoami() -> Result<()> {
    print_whoami(&Session::restore(http_client())?).await
}

async fn print_whoami(session: &Session) -> Result<()> {
    let account = session.account().await;
    println!("user      {} <{}>", account.name, account.upn);
    println!("tenant    {}", account.tenant);
    println!("oid       {}", account.oid);

    let skype = session.skype_token().await?;
    let ttl = skype.expires_at.duration_since(std::time::SystemTime::now()).unwrap_or_default();
    println!("skype     ok, expires in {} min, region {}", ttl.as_secs() / 60, skype.region);
    let chat = skype.gtms("chatService").unwrap_or("?");
    println!("chat host {chat}");
    let mut keys: Vec<_> = skype.region_gtms.keys().map(String::as_str).collect();
    keys.sort();
    println!("gtms keys {}", keys.join(", "));

    // Smoke test: the skypetoken is accepted by chatsvc.
    let resp = session
        .http()
        .get(format!("{chat}/v1/users/ME/properties"))
        .header("Authentication", format!("skypetoken={}", skype.token))
        .send()
        .await?;
    println!("chatsvc   GET /v1/users/ME/properties -> {}", resp.status());

    // FOCI: the same refresh token works for other audiences.
    for scope in [auth::scope::CHATSVCAGG, auth::scope::PRESENCE, auth::scope::GRAPH] {
        let ok = session.access_token(scope).await.map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string());
        println!("token     {scope} -> {ok}");
    }
    Ok(())
}

async fn gtms(filter: &str) -> Result<()> {
    let skype = Session::restore(http_client())?.skype_token().await?;
    let mut entries: Vec<_> = skype.region_gtms.iter().filter(|(k, _)| k.contains(filter)).collect();
    entries.sort_by_key(|(k, _)| k.as_str());
    for (k, v) in entries {
        println!("{k:40} {v}");
    }
    Ok(())
}

/// Raw GET for protocol exploration. Prints status and pretty JSON to stdout.
async fn raw_get(svc: &str, path: &str) -> Result<()> {
    let session = Session::restore(http_client())?;
    let skype = session.skype_token().await?;
    let req = match svc {
        "chat" => session
            .http()
            .get(format!("{}{path}", skype.gtms("chatService").unwrap_or_default()))
            .header("Authentication", format!("skypetoken={}", skype.token)),
        "csa" => session
            .http()
            .get(format!("{}{path}", skype.gtms("chatSvcAggAfd").unwrap_or_default()))
            .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
            .header("x-skypetoken", &skype.token),
        "mt" => session
            .http()
            .get(format!("{}{path}", skype.gtms("middleTier").unwrap_or_default()))
            .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
            .header("x-skypetoken", &skype.token)
            .header("x-ms-client-type", "cdlworker")
            .header("x-ms-client-version", "1415/26100212018")
            .header("x-ms-migration", "True")
            .header("x-ms-client-caller", "cal-grid-app-load")
            .header("accept", "application/json"),
        "url" => session.http().get(path).header("Authentication", format!("skypetoken={}", skype.token)),
        "nss" => session
            .http()
            .get(format!("{}{path}", skype.gtms("middleTier").unwrap_or_default().replace("/api/mt/", "/api/nss/")))
            .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
            .header("x-skypetoken", &skype.token),
        "graph" => session
            .http()
            .get(format!("https://graph.microsoft.com{path}"))
            .bearer_auth(session.access_token(auth::scope::GRAPH).await?),
        "ams" => session.http().get(path).header("Authorization", format!("skype_token {}", skype.token)),
        _ => return Err(Error::Other(format!("unknown service {svc}"))),
    };
    let resp = req.send().await?;
    eprintln!("HTTP {}", resp.status());
    let body = resp.text().await?;
    match serde_json::from_str::<serde_json::Value>(&body) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
        Err(_) => println!("{body}"),
    }
    Ok(())
}

async fn profiles(mris: &[String]) -> Result<()> {
    let session = Session::restore(http_client())?;
    for p in teams_core::mt::fetch_short_profiles(&session, mris).await? {
        println!("{:50} {:30} {}", p.mri, p.display_name.unwrap_or_default(), p.job_title.unwrap_or_default());
    }
    Ok(())
}

fn store() -> Result<Store> {
    Store::open(&teams_store::default_path()).map_err(|e| Error::Other(e.to_string()))
}

fn store_err(e: teams_store::Error) -> Error {
    match e {
        teams_store::Error::Teams(e) => e,
        e => Error::Other(e.to_string()),
    }
}

async fn sync() -> Result<()> {
    let session = Session::restore(http_client())?;
    let store = std::sync::Mutex::new(store()?);
    let t = Instant::now();
    let sb = sync::sync_sidebar(&session, &store).await.map_err(store_err)?;
    let channels: usize = sb.teams.iter().map(|t| t.channels.len()).sum();
    println!("{} teams, {channels} channels, {} chats in {:?}", sb.teams.len(), sb.chats.len(), t.elapsed());
    println!("cache: {}", teams_store::default_path().display());
    Ok(())
}

/// Chats in the order Teams shows them: most recent activity first, hidden ones skipped.
fn sorted_chats(store: &Store) -> Result<Vec<Chat>> {
    let sb = store.sidebar().map_err(store_err)?.ok_or(Error::Other("no cache yet, run `probe sync`".into()))?;
    let mut chats: Vec<Chat> = sb.chats.into_iter().filter(|c| !c.hidden).collect();
    chats.sort_by(|a, b| last_activity(b).cmp(last_activity(a)));
    Ok(chats)
}

fn last_activity(c: &Chat) -> &str {
    c.last_message.as_ref().and_then(|m| m.original_arrival_time.as_deref()).unwrap_or("")
}

/// Title, or the other members' names for untitled chats (like Teams does).
fn chat_name(store: &Store, me: &str, chat: &Chat) -> String {
    if let Some(t) = chat.title.as_deref().filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    let names: Vec<String> = chat
        .members
        .iter()
        .filter(|m| !m.mri.ends_with(me))
        .filter_map(|m| store.profile(&m.mri).ok().flatten()?.display_name)
        .collect();
    if names.is_empty() { "(unnamed chat)".into() } else { names.join(", ") }
}

fn chats(limit: usize) -> Result<()> {
    let store = store()?;
    let me = Session::restore(http_client())?;
    let me = tokio::runtime::Runtime::new().unwrap().block_on(me.account()).oid;
    for (i, c) in sorted_chats(&store)?.iter().take(limit).enumerate() {
        let unread = if c.is_read { ' ' } else { '*' };
        let kind = if c.chat_type == "meeting" { "meeting" } else if c.is_one_on_one { "1:1" } else { "group" };
        let when = last_activity(c).get(..16).unwrap_or("").replace('T', " ");
        let preview = c.last_message.as_ref().map(|m| html_to_text(&m.content)).unwrap_or_default();
        println!("{i:3} {unread} {when}  {kind:7} {:32.32}  {:.60}", chat_name(&store, &me, c), preview);
    }
    Ok(())
}

async fn history(which: &str, older: bool) -> Result<()> {
    let session = Session::restore(http_client())?;
    let store = std::sync::Mutex::new(store()?);
    let conv = match which.parse::<usize>() {
        Ok(i) => sorted_chats(&store.lock().unwrap())?.get(i).ok_or(Error::Other(format!("no chat #{i}")))?.id.clone(),
        Err(_) => which.to_string(),
    };
    let t = Instant::now();
    let n = if older {
        sync::load_older(&session, &store, &conv).await
    } else {
        sync::sync_messages(&session, &store, &conv).await
    }
    .map_err(store_err)?;
    let messages = store.lock().unwrap().messages(&conv, 40).map_err(store_err)?;
    for m in &messages {
        let when = m.arrival_time.as_deref().and_then(|t| t.get(..16)).unwrap_or("").replace('T', " ");
        let who = m.display_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| m.sender_mri().to_string());
        let body = if m.is_deleted() {
            "(deleted)".to_string()
        } else if m.message_type.starts_with("RichText") || m.message_type == "Text" {
            html_to_text(&m.content)
        } else {
            format!("[{}]", m.message_type)
        };
        let edited = if m.is_edited() { " (edited)" } else { "" };
        println!("{when}  {who:24.24}  {body:.100}{edited}");
    }
    eprintln!("-- {conv}: {n} received in {:?}, showing last {}", t.elapsed(), messages.len());
    Ok(())
}

/// Plain-text preview for the terminal; the GUI renders the HTML properly.
fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn listen(secs: u64) -> Result<()> {
    use teams_core::trouter::{self, Event};
    let session = std::sync::Arc::new(Session::restore(http_client())?);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let epid = trouter::uuid_v4();
    tokio::spawn(trouter::run(session.clone(), epid.clone(), tx));
    // Presence of 1:1 chat partners (from the cache), subscribed once connected.
    let me = session.account().await.oid;
    let partners: Vec<String> = store()?
        .sidebar()
        .map_err(store_err)?
        .map(|sb| sb.chats.into_iter().filter(|c| c.is_one_on_one).flat_map(|c| c.members).map(|m| m.mri).filter(|m| !m.ends_with(&me)).collect())
        .unwrap_or_default();
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(secs));
    tokio::pin!(deadline);
    let t = Instant::now();
    loop {
        tokio::select! {
            _ = &mut deadline => return Ok(()),
            ev = rx.recv() => match ev {
                Some(Event::Push(p)) if p.is_presence() => {
                    let batch: teams_core::presence::PresenceBatch = serde_json::from_value(p.body).unwrap_or_default();
                    for u in batch.presence {
                        println!("{:6.1}s presence {} {:?} {}", t.elapsed().as_secs_f32(), u.mri, u.presence.availability, u.presence.activity);
                    }
                }
                Some(Event::Push(p)) => {
                    let e = p.event().unwrap_or_default();
                    let mt = e.resource.get("messagetype").and_then(|v| v.as_str()).unwrap_or("");
                    println!("{:6.1}s push {:22} {:18} conv={}", t.elapsed().as_secs_f32(), e.resource_type, mt,
                        e.conversation_id().unwrap_or_default());
                }
                Some(Event::Connected { surl }) => {
                    println!("{:6.1}s Connected; subscribing presence of {} people", t.elapsed().as_secs_f32(), partners.len());
                    if let Err(e) = teams_core::presence::subscribe(&session, &epid, &surl, &partners, true).await {
                        println!("subscribe failed: {e}");
                    }
                }
                Some(other) => println!("{:6.1}s {other:?}", t.elapsed().as_secs_f32()),
                None => return Ok(()),
            }
        }
    }
}

/// Message actions on an existing message (fetched from the server first).
async fn act(conv: &str, action: &str, msg_id: &str, arg: Option<&str>) -> Result<()> {
    use teams_core::chat;
    let session = Session::restore(http_client())?;
    let page = chat::latest(&session, conv, 50, 1).await?;
    let mut msg = page.messages.into_iter().find(|m| m.id == msg_id).ok_or(Error::Other(format!("message {msg_id} not in the latest 50")))?;
    msg.conversation_id = conv.to_string();
    match action {
        "edit" => {
            // Same path as the app: mentions, inline images and the quote are kept.
            chat::edit(&session, &msg, &chat::edited(&msg, arg.unwrap_or("edited"))).await?
        }
        "delete" => chat::delete(&session, conv, msg_id).await?,
        "react" => chat::set_reaction(&session, conv, msg_id, arg.unwrap_or("like"), true).await?,
        "unreact" => chat::set_reaction(&session, conv, msg_id, arg.unwrap_or("like"), false).await?,
        "read" => chat::mark_read(&session, conv, &msg).await?,
        "typing" => chat::send_typing(&session, conv).await?,
        "save" => chat::save(&session, &msg).await?,
        "unsave" => chat::unsave(&session, conv, msg_id).await?,
        "pin" | "unpin" => {
            teams_core::csa::set_message_pinned(&session, conv, msg_id, action == "pin").await?;
            println!("pinned now: {:?}", teams_core::csa::pinbar(&session, conv).await?.pinned_messages());
        }
        // `forward <dest> [note]`: arg is "dest" or "dest|note".
        "forward" => {
            let (dest, note) = arg.unwrap_or(conv).split_once('|').unwrap_or((arg.unwrap_or(conv), ""));
            chat::forward(&session, &msg, dest, note).await?;
        }
        "quote" => {
            let out = chat::Outgoing {
                html: format!("<p>{}</p>", arg.unwrap_or("quoted reply")),
                quote: Some(chat::Quote {
                    message_id: msg.id.clone(),
                    sender_mri: msg.sender_mri().to_string(),
                    sender_name: msg.display_name.clone().unwrap_or_default(),
                    text: teams_core::richtext::html_to_plain(&msg.content),
                }),
                ..Default::default()
            };
            let id = chat::send(&session, conv, &out).await?;
            println!("quoted reply id {id}");
        }
        other => return Err(Error::Other(format!("unknown action {other}"))),
    }
    println!("{action} ok");
    Ok(())
}

async fn presence_cmd(set: Option<&str>) -> Result<()> {
    use teams_core::presence::{self, Availability};
    let session = Session::restore(http_client())?;
    let epid = teams_core::trouter::uuid_v4();
    let me = format!("8:orgid:{}", session.account().await.oid);
    match set {
        Some("reset") => presence::force_availability(&session, &epid, None).await?,
        Some(s) => {
            let a: Availability = serde_json::from_value(serde_json::json!(s)).map_err(|e| Error::Other(e.to_string()))?;
            presence::force_availability(&session, &epid, Some(a)).await?;
        }
        None => {}
    }
    for u in presence::get(&session, &epid, &[me]).await? {
        println!("{:?} / {}", u.presence.availability, u.presence.activity);
    }
    Ok(())
}

/// A live call (M9 signaling, M10 media: ICE + DTLS-SRTP, Opus silence out): logs the
/// sequence with timings. Always leaves, also on errors, Ctrl-C and timeout.
/// `call … --watch`: receive other endpoints' video.
static WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `call … --hand-react`: raise hand, two reactions, lower hand.
static HAND_REACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `call … --mute-for N`: mute the media and the endpoint 5 s after acceptance, unmute N s later.
static MUTE_FOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

async fn call(kind: &str, secs: u64, audio: teams_media::audio::AudioConfig, share: Option<(String, teams_media::share::Quality, u64)>, camera: u64) -> Result<()> {
    use std::sync::Arc;
    use std::time::Duration;
    use teams_core::calling::{self, Call, Me, OfferParams};
    use teams_core::trouter::{self, Event};

    let secs = secs.clamp(5, 120);
    let session = Arc::new(Session::restore(http_client())?);
    let account = session.account().await;
    let t = Instant::now();
    let log = |what: String| println!("{:7.2}s {what}", t.elapsed().as_secs_f32());

    // The calling Trouter socket, registered as SkypeSpacesWeb.
    let (tx, mut raw) = tokio::sync::mpsc::unbounded_channel();
    let epid = trouter::uuid_v4();
    let trouter_task = tokio::spawn(trouter::run_as(session.clone(), epid.clone(), &calling::TROUTER, tx));
    // Stamp events on arrival: the call loop is busy during its own POSTs.
    let (stamped, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(ev) = raw.recv().await {
            if stamped.send((t.elapsed().as_secs_f32(), ev)).is_err() {
                break;
            }
        }
    });
    let surl = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match rx.recv().await {
                Some((_, Event::Connected { surl })) => return Ok(surl),
                Some((_, Event::SignedOut(e) | Event::Disconnected(e))) => return Err(Error::Other(e)),
                Some(_) => {}
                None => return Err(Error::Other("trouter stopped".into())),
            }
        }
    })
    .await
    .map_err(|_| Error::Other("calling trouter: no connection in 20 s".into()))??;
    log(format!("calling trouter connected + registered (SkypeSpacesWeb), surl host {}", surl.split('/').nth(2).unwrap_or("")));

    let me = Me {
        mri: format!("8:orgid:{}", account.oid),
        display_name: account.name.clone(),
        endpoint_id: trouter::uuid_v4(),
        participant_id: trouter::uuid_v4(),
    };
    let mut call = Call::new(me, &surl);
    // M10: str0m owns the host candidate socket, the ICE credentials and the DTLS certificate.
    let sock = calling::host_candidate_socket().map_err(|e| Error::Other(e.to_string()))?;
    let mut params = OfferParams::new(sock.local_addr().map_err(|e| Error::Other(e.to_string()))?.ip(), 0, String::new());
    let mut media = teams_media::Media::new(sock, params.audio_ssrc, (params.share_ssrc, params.share_rtx_ssrc), (params.camera_ssrc, params.camera_rtx_ssrc())).map_err(Error::Other)?;
    let local = media.local();
    (params.port, params.ufrag, params.pwd, params.fingerprint) = (local.addr.port(), local.ufrag, local.pwd, local.fingerprint);
    let offer = calling::offer_sdp(&params);
    log(format!("offer: 13 m-lines, host candidate {}, chain id {}, camera SSRC {}", local.addr, call.chain_id, params.camera_ssrc));

    let mut media = Some(media);
    let mut running = None;
    let share = match share {
        Some((target, quality, n)) => Some((share_source(&target)?, quality, n)),
        None => None,
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|e| Error::Other(e.to_string()))?;
    let result = tokio::select! {
        r = run_call(kind, secs, &session, &account, &mut call, &offer, &mut rx, &mut media, &mut running, audio, share, camera, &log) => r,
        _ = tokio::signal::ctrl_c() => Err(Error::Other("interrupted".into())),
        _ = term.recv() => Err(Error::Other("terminated".into())),
    };
    if let Err(e) = &result {
        log(format!("error: {e}"));
    }
    if call.conversation.is_some() {
        match call.leave(&session).await {
            Ok(()) => log("POST leave -> ok".into()),
            Err(e) => log(format!("POST leave failed: {e}")),
        }
        // Drain the end callbacks (call/end, conversationEnd, evt 116).
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            while let Some((at, ev)) = rx.recv().await {
                print_trouter_event(&mut call, at, ev);
            }
        })
        .await;
    }
    if let Some(r) = running.take() {
        log(format!("media stopped: {}", media_stats(&r.stop())));
    }
    trouter_task.abort();
    if let Err(e) = trouter::unregister(&session, &epid).await {
        log(format!("registrar DELETE failed: {e}"));
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_call(
    kind: &str,
    secs: u64,
    session: &std::sync::Arc<Session>,
    account: &teams_core::session::Account,
    call: &mut teams_core::calling::Call,
    offer: &str,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<(f32, teams_core::trouter::Event)>,
    media: &mut Option<teams_media::Media>,
    running: &mut Option<teams_media::Running>,
    audio: teams_media::audio::AudioConfig,
    share: Option<(ShareSource, teams_media::share::Quality, u64)>,
    camera: u64,
    log: &impl Fn(String),
) -> Result<()> {
    use std::time::Duration;
    use teams_core::calling;

    let mut add = None;
    match kind {
        "meetnow" => {
            let mref = dev_meeting(session, account, log).await?;
            call.open_meeting(session, &mref).await?;
            let c = call.conversation.as_ref().unwrap();
            log(format!("POST epconv -> {} conversation, {} links", c.conversation_type, c.links.len()));
            let sent = Instant::now();
            let roster = call.join_meeting(session, &mref, offer).await?;
            log(format!("POST conversationController (join + offer) -> ok after {:.2} s, roster has {} participants",
                sent.elapsed().as_secs_f32(), roster.len()));
        }
        _ => {
            call.start_test_call(session, offer).await?;
            let c = call.conversation.as_ref().unwrap();
            log(format!("POST epconv (test call + offer) -> {} conversation, {} links", c.conversation_type, c.links.len()));
            // In the background: the add only returns once our media is up, and the
            // call/acceptance with the MP's answer arrives meanwhile.
            let url = c.link("addParticipantAndModality").ok_or(Error::Other("no addParticipantAndModality link".into()))?.to_string();
            let body = calling::add_bot_body(&call.me, &call.cb, calling::ECHO_BOT);
            let (session, chain, sent) = (session.clone(), call.chain_id.clone(), Instant::now());
            add = Some(tokio::spawn(async move { calling::post(&session, &chain, &url, &body).await.map(|_| sent.elapsed()) }));
        }
    }

    // Keep the broker long-poll going like the web client.
    let poll = call.conversation.as_ref().and_then(|c| c.link("subscribe")).map(|url| {
        let (session, chain, mut url) = (session.clone(), call.chain_id.clone(), url.to_string());
        tokio::spawn(async move {
            loop {
                match calling::subscribe(&session, &chain, &url).await {
                    Ok(next) => url = next,
                    Err(e) => {
                        eprintln!("broker subscribe: {e}");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            }
        })
    });
    let result = in_call(secs, &session, call, rx, media, running, add, audio, share, camera, log).await;
    if let Some(p) = poll {
        p.abort();
    }
    result
}

/// Until the deadline or the call ends: print callbacks, start media on the MP's answer,
/// then mute, unmute and send one keepalive once the call is accepted.
#[allow(clippy::too_many_arguments)]
async fn in_call(
    secs: u64,
    session: &Session,
    call: &mut teams_core::calling::Call,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<(f32, teams_core::trouter::Event)>,
    media: &mut Option<teams_media::Media>,
    running: &mut Option<teams_media::Running>,
    mut add: Option<tokio::task::JoinHandle<Result<std::time::Duration>>>,
    audio: teams_media::audio::AudioConfig,
    share: Option<(ShareSource, teams_media::share::Quality, u64)>,
    camera: u64,
    log: &impl Fn(String),
) -> Result<()> {
    // With real or test audio, stay unmuted (an ear test should not go silent for 4 s).
    let toggle_mute = audio == teams_media::audio::AudioConfig::default() && share.is_none() && camera == 0;
    let mut sharing = false;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let mut camera_on = false;
    let (mut hand, mut hand_step) = (None::<String>, 0u32);
    use std::time::Duration;
    use teams_core::calling::CallEvent;

    let ends = std::time::Instant::now() + Duration::from_secs(secs);
    let deadline = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(deadline);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut accepted_at: Option<std::time::Instant> = None;
    let mut step = 0;
    let (media_tx, mut media_rx) = tokio::sync::mpsc::unbounded_channel();
    let watch = WATCH.load(std::sync::atomic::Ordering::Relaxed);
    let mut video = Watch::default();
    loop {
        tokio::select! {
            _ = &mut deadline => {
                log(format!("{secs} s elapsed"));
                video.dump("", log);
                return Ok(());
            }
            Some(ev) = media_rx.recv() => log(match ev {
                teams_media::MediaEvent::Stats(s) => media_stats(&s),
                teams_media::MediaEvent::VideoStats(v) => video_stats(&v),
                teams_media::MediaEvent::Talking(t) => format!("media: talking sources {t:?}"),
                teams_media::MediaEvent::Mcp(ev) => {
                    if matches!(ev, teams_media::mcp::McpEvent::Unavailable(_)) && !video.http {
                        video.http = true;
                        video.resend(session, call, log).await;
                    }
                    format!("media: MCP {ev:?}")
                }
                ev => format!("media: {ev:?}"),
            }),
            r = async { add.as_mut().unwrap().await }, if add.is_some() => {
                add = None;
                match r.map_err(|e| teams_core::Error::Other(e.to_string()))? {
                    Ok(took) => log(format!("POST add (echo bot) -> ok after {:.2} s", took.as_secs_f32())),
                    Err(e) => return Err(e),
                }
            }
            ev = rx.recv() => match ev {
                Some((at, ev)) => match {
                    // The MP's layer requests for our camera go to the media thread.
                    if let teams_core::trouter::Event::Push(p) = &ev {
                        if p.path.contains("/call/controlVideoStreaming") {
                            for (source, params) in teams_core::calling::control_video_streaming(&p.body) {
                                log(format!("<= controlVideoStreaming source {source}: {params:?}  {:.400}", p.body.to_string()));
                                if let Some(m) = running.as_ref() {
                                    m.video_request(source, params.iter().map(|p| teams_media::camera::Layer::parse(p)).collect());
                                }
                            }
                        }
                    }
                    print_trouter_event(call, at, ev)
                } {
                    Some(CallEvent::Accepted(a)) => {
                        accepted_at.get_or_insert_with(std::time::Instant::now);
                        if let Some(mut m) = media.take() {
                            let answer = teams_media::msdp::parse_answer(&a.answer_sdp).map_err(teams_core::Error::Other)?;
                            let tx = media_tx.clone();
                            if watch {
                                let frames = teams_media::video::VideoFrames::new(|| {});
                                m = m.with_video(frames.clone());
                                video.frames = Some(frames);
                                video.stream_ids = answer.media.iter().filter_map(|l| Some((l.mid.clone(), l.stream_id?))).collect();
                            }
                            let controls = std::sync::Arc::new(teams_media::audio::Controls::default());
                            let opening = teams_media::audio::Opening::start(audio.clone(), controls.clone());
                            *running = Some(m.start(&answer, opening, controls, move |ev| {
                                let _ = tx.send(ev);
                            }).map_err(teams_core::Error::Other)?);
                            log(format!("media: started, {} MP candidates, setup {}", answer.candidates.len(), answer.setup));
                        }
                    }
                    Some(CallEvent::Ended { .. }) => {
                        log("the server ended the call".into());
                        return Ok(());
                    }
                    Some(CallEvent::Roster(r)) => {
                        if share.is_some() {
                            for p in r.iter().filter(|p| p.mri == call.me.mri) {
                                log(format!("roster: we are {}sharing", if p.endpoints.iter().any(|e| e.sharing) { "" } else { "not " }));
                            }
                        }
                        if watch {
                            teams_core::calling::merge_roster(&mut video.roster, r);
                            let eps: Vec<String> = video.roster.iter().flat_map(|p| &p.endpoints)
                                .map(|e| format!("{}{} cam {:?} share {:?}", &e.id[..8.min(e.id.len())], if e.id == call.me.endpoint_id { " (us)" } else { "" }, e.video, e.share))
                                .collect();
                            log(format!("roster endpoints: {}", eps.join(", ")));
                            video.subscribe(session, call, running.as_ref(), log).await;
                        }
                    }
                    _ => {}
                },
                None => return Err(teams_core::Error::Other("trouter stopped".into())),
            },
            _ = tick.tick() => {
                let Some(at) = accepted_at else { continue };
                let after = at.elapsed().as_secs();
                if watch && after > 0 && after % 10 == 0 {
                    video.dump(&format!("-{after}s"), log);
                }
                // Share from 3 s after acceptance until 12 s before the end; with --shares N,
                // N shares in that span, each followed by an 8 s pause.
                if let (Some((source, quality, n)), Some(m)) = (&share, running.as_ref()) {
                    let cycle = secs.saturating_sub(15) / n;
                    let pause = (*n > 1 && (after.saturating_sub(3) % cycle) + 8 >= cycle) || after.saturating_sub(3) / cycle >= *n;
                    if !sharing && step >= 1 && after >= 3 && after + 15 < secs && !pause {
                        sharing = true;
                        let size = start_share(m, source, *quality).map_err(teams_core::Error::Other)?;
                        log(format!("share: capturing {:?} at {}x{}", source_title(source), size.0, size.1));
                        match call.start_sharing(session).await {
                            Ok(()) => log("POST updateParticipantProperties (screenSharer) + updateMediaDescriptions (mid 11 sendonly) -> ok".into()),
                            Err(e) => log(format!("start sharing failed: {e}")),
                        }
                    } else if sharing && (pause || ends.saturating_duration_since(std::time::Instant::now()) <= Duration::from_secs(12)) {
                        sharing = false;
                        m.stop_share();
                        match call.stop_sharing(session).await {
                            Ok(()) => log("POST updateMediaDescriptions (mid 11 recvonly) -> ok".into()),
                            Err(e) => log(format!("stop sharing failed: {e}")),
                        }
                    }
                }
                // Camera from 3 s after acceptance until 12 s before the end, in `camera` on → off
                // cycles, each followed by a 6 s pause. Always the synthetic pattern.
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if let (true, Some(m)) = (camera > 0, running.as_ref()) {
                    let cycle = (secs.saturating_sub(15) / camera).max(8);
                    let pause = (after.saturating_sub(3) % cycle) + 6 >= cycle || after.saturating_sub(3) / cycle >= camera;
                    if !camera_on && step >= 1 && after >= 3 && after + 15 < secs && !pause {
                        camera_on = true;
                        m.start_camera(&teams_media::webcam::Source::Synthetic, Default::default()).map_err(teams_core::Error::Other)?;
                        match call.start_camera(session).await {
                            Ok(()) => log("camera on (synthetic): POST applyChannelParameters + updateMediaDescriptions (mid 1 sendrecv) -> ok".into()),
                            Err(e) => log(format!("camera on failed: {e}")),
                        }
                    } else if camera_on && (pause || ends.saturating_duration_since(std::time::Instant::now()) <= Duration::from_secs(12)) {
                        camera_on = false;
                        m.stop_camera();
                        match call.stop_camera(session).await {
                            Ok(()) => log("camera off: POST updateMediaDescriptions (mid 1 recvonly) -> ok".into()),
                            Err(e) => log(format!("camera off failed: {e}")),
                        }
                    }
                }
                // --hand-react: hand up at 4 s, like at 7 s, heart at 9 s, hand down at 14 s.
                if HAND_REACT.load(std::sync::atomic::Ordering::Relaxed) {
                    let due = matches!((hand_step, after), (0, 4..) | (1, 7..) | (2, 9..) | (3, 14..));
                    if due {
                        hand_step += 1;
                    }
                    match hand_step {
                        1 if due => match call.raise_hand(session).await {
                            Ok(id) => {
                                log(format!("POST publishState (raiseHands) -> stateId {id}"));
                                hand = Some(id);
                            }
                            Err(e) => log(format!("raise hand failed: {e}")),
                        },
                        2 | 3 if due => {
                            let name = if hand_step == 2 { "like" } else { "heart" };
                            match call.react(session, name).await {
                                Ok(()) => log(format!("POST sendMessage (Reaction {name}) -> ok")),
                                Err(e) => log(format!("reaction failed: {e}")),
                            }
                        }
                        4 if due => {
                            if let Some(id) = hand.take() {
                                match call.lower_hand(session, &id).await {
                                    Ok(()) => log("POST removeState (lower hand) -> ok".into()),
                                    Err(e) => log(format!("lower hand failed: {e}")),
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let mute_for = MUTE_FOR.load(std::sync::atomic::Ordering::Relaxed);
                if let (true, Some(m)) = (mute_for > 0 && (after == 5 || after == 5 + mute_for), running.as_ref()) {
                    let muted = after == 5;
                    m.set_muted(muted);
                    match call.update_endpoint_state(session, Some(muted)).await {
                        Ok(()) => log(format!("media muted {muted}; POST updateEndpointState -> ok")),
                        Err(e) => log(format!("POST updateEndpointState ({muted}) failed: {e}")),
                    }
                }
                // Post-join state, mute, unmute, one keepalive: like the web client, compressed.
                let action = match (step, after) {
                    (0, 1..) => Some(None),
                    (1, 5..) if toggle_mute => Some(Some(true)),
                    (2, 9..) if toggle_mute => Some(Some(false)),
                    (1 | 2, _) if !toggle_mute => {
                        step = 3;
                        None
                    }
                    _ => None,
                };
                if let Some(muted) = action {
                    step += 1;
                    let what = match muted { None => "post-join state", Some(true) => "mute", Some(false) => "unmute" };
                    match call.update_endpoint_state(session, muted).await {
                        Ok(()) => log(format!("POST updateEndpointState ({what}) -> ok")),
                        Err(e) => log(format!("POST updateEndpointState ({what}) failed: {e}")),
                    }
                } else if step == 3 && after >= 12 {
                    step += 1;
                    match call.keepalive(session).await {
                        Ok(()) => log("POST callLeg keepalive -> ok".into()),
                        Err(e) => log(format!("POST callLeg keepalive failed: {e}")),
                    }
                    // Who the server thinks is in the call (read-only).
                    if let Some(url) = call.conversation.as_ref().and_then(|c| c.link("getAllParticipants")) {
                        let body = serde_json::json!({"from": call.me.json()});
                        match teams_core::calling::post(session, &call.chain_id, url, &body).await {
                            Ok(v) => log(format!("POST getAllParticipants -> {:.800}", v.to_string())),
                            Err(e) => log(format!("POST getAllParticipants failed: {e:.600}")),
                        }
                    }
                }
            }
        }
    }
}

/// `--watch`: the roster, our subscriptions and the received frames.
#[derive(Default)]
struct Watch {
    roster: Vec<teams_core::calling::Participant>,
    subs: teams_core::video::Subscriptions,
    frames: Option<std::sync::Arc<teams_media::video::VideoFrames>>,
    stream_ids: std::collections::HashMap<String, u32>,
    /// MCP failed: requests go over HTTP.
    http: bool,
    /// The last share subscribed (`PROBE_KEEP_SHARE`).
    kept_share: Option<teams_core::video::Want>,
}

impl Watch {
    /// Every other endpoint's camera (720p) and the first share (1080p), our own other
    /// endpoints included (the remote in a test is often our own second endpoint).
    async fn subscribe(&mut self, session: &Session, call: &teams_core::calling::Call, media: Option<&teams_media::Running>, log: &impl Fn(String)) {
        use teams_core::video::{FS_720P, FS_1080P, Want};
        if self.stream_ids.is_empty() {
            return; // no answer yet; the next roster update subscribes
        }
        let others = || self.roster.iter().flat_map(|p| &p.endpoints).filter(|e| e.in_call && e.id != call.me.endpoint_id);
        let cameras: Vec<Want> = others().filter_map(|e| Some(Want { source: e.video?, max_fs: FS_720P })).collect();
        let mut share = others().find_map(|e| Some(Want { source: e.share?, max_fs: FS_1080P }));
        // PROBE_KEEP_SHARE=1: stay on the first share, subscribed even while it is stopped (a
        // viewer that missed the stop; other endpoints' shares are ignored).
        if std::env::var_os("PROBE_KEEP_SHARE").is_some() && self.kept_share.is_some() {
            share = self.kept_share;
        }
        self.kept_share = share;
        let requests = self.subs.update(&cameras, share);
        self.send(session, call, media, requests, log).await;
        if let Some(f) = &self.frames {
            f.set_visible(self.subs.lines().map(|(m, _)| m.to_string()));
        }
    }

    /// MCP `sr` while it works, else (or with PROBE_SR=http) the HTTP form.
    async fn send(&self, session: &Session, call: &teams_core::calling::Call, media: Option<&teams_media::Running>, requests: Vec<teams_core::video::Request>, log: &impl Fn(String)) {
        let how = std::env::var("PROBE_SR").unwrap_or_default();
        for r in requests {
            let Some(&msid) = self.stream_ids.get(&r.mid) else { continue };
            let sent = match (how.as_str(), media) {
                ("", Some(m)) if !self.http => {
                    m.send_mcp(teams_core::video::sr_message(&r, msid));
                    Ok("(MCP sr)".into())
                }
                _ => teams_core::video::send_request(session, call, &r, msid).await.map(|v| v.to_string()),
            };
            match sent {
                Ok(v) => log(format!("video: mid {} <- source {:?} ({} MB/frame) -> {v:.300}", r.mid, r.source, r.max_fs)),
                Err(e) => log(format!("video: request mid {} failed: {e:.400}", r.mid)),
            }
        }
    }

    async fn resend(&self, session: &Session, call: &teams_core::calling::Call, log: &impl Fn(String)) {
        self.send(session, call, None, self.subs.all(), log).await;
    }

    /// `PROBE_VIDEO_DUMP=<dir>`: the last frame of each line as `mid<N><tag>.pgm` (every 10 s
    /// with the call's age as the tag, and at the end without).
    fn dump(&self, tag: &str, log: &impl Fn(String)) {
        let (Some(dir), Some(frames)) = (std::env::var_os("PROBE_VIDEO_DUMP"), &self.frames) else { return };
        for (mid, slot) in frames.take() {
            let path = std::path::Path::new(&dir).join(format!("mid{mid}{tag}.pgm"));
            let r = std::fs::write(&path, slot.frame.luma_pgm());
            log(format!("video: mid {mid} frame {:?} (csrc {:?}, {} decoded) -> {} {r:?}", slot.frame.size(), slot.csrc, slot.decoded, path.display()));
        }
    }
}

fn video_stats(v: &[(String, teams_media::video::VideoStats)]) -> String {
    let lines: Vec<String> = v
        .iter()
        .map(|(mid, s)| {
            format!(
                "mid {mid}: {} pkts, {} AUs, {} decoded {}x{}, lost {} skipped {} dropped {} PLI {}",
                s.packets, s.frames, s.decoded, s.width, s.height, s.lost, s.skipped, s.dropped, s.keyframe_requests
            )
        })
        .collect();
    format!("video: {}", if lines.is_empty() { "nothing received".into() } else { lines.join(" | ") })
}

/// `--aec` / `--ns`: echo cancellation and noise suppression on.
fn processing(args: &[String]) -> teams_media::audio::Processing {
    teams_media::audio::Processing { echo_cancellation: args.iter().any(|a| a == "--aec"), noise_suppression: args.iter().any(|a| a == "--ns") }
}

fn dbfs(v: f32) -> String {
    if v > 0.0 { format!("{:.0}", 20.0 * v.log10()) } else { "-inf".into() }
}

/// No call: plays `--play tone|noise|none` (-9 / -7 dBFS) through the call pipeline on the
/// default speaker (or `--speaker <id>`) for `secs` and prints what the mic (or `--mic
/// <id>`) sends each second (mean level). `--aec` / `--ns` as for calls; `--toggle` switches
/// echo cancellation halfway.
fn audio_bench(secs: u64, args: &[String]) -> Result<()> {
    use teams_media::audio::{AudioConfig, Pipeline, Sink, Source};
    let play = args.iter().position(|a| a == "--play").and_then(|i| args.get(i + 1)).map_or("tone", String::as_str);
    let toggle = args.iter().any(|a| a == "--toggle");
    let device = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    if [device("--mic"), device("--speaker")].iter().flatten().any(|id| id.contains("MSLoopbackDriverDevice")) {
        // It wedged coreaudiod once (2026-11-04); never again.
        return Err(Error::Other("not on the Microsoft Teams Audio device".into()));
    }
    let config = AudioConfig { source: Source::Mic(device("--mic")), sink: Sink::Speaker(device("--speaker")), processing: processing(args) };
    let controls = std::sync::Arc::new(teams_media::audio::Controls::default());
    let (mut p, errors) = Pipeline::new(&config, controls.clone()).map_err(Error::Other)?;
    println!("audio-bench: play {play}, {:?}, errors {errors:?}", config.processing);
    let mut enc = teams_media::opus::Encoder::new().map_err(Error::Other)?;
    let (mut phase, mut rng) = (0f32, 0x2545_f491u32);
    let frames = secs * 50;
    let mut levels = Vec::new();
    let start = Instant::now();
    for i in 0..frames {
        if toggle && i == frames / 2 {
            controls.echo_cancellation.store(!config.processing.echo_cancellation, std::sync::atomic::Ordering::Relaxed);
        }
        let frame: Vec<f32> = (0..teams_media::opus::FRAME_SAMPLES)
            .map(|_| match play {
                "tone" => {
                    phase = (phase + 440.0 * std::f32::consts::TAU / 48_000.0) % std::f32::consts::TAU;
                    0.5 * phase.sin()
                }
                // White noise, uniform: RMS = 0.8 / sqrt(3), about -7 dBFS.
                "noise" => {
                    rng ^= rng << 13;
                    rng ^= rng >> 17;
                    rng ^= rng << 5;
                    0.8 * (rng as f32 / u32::MAX as f32 * 2.0 - 1.0)
                }
                _ => 0.0,
            })
            .collect();
        p.receive(i, &enc.encode(&frame).map_err(Error::Other)?);
        p.playout();
        p.next_packet();
        if i % 50 == 49 {
            let s = p.take_stats();
            println!("  {:3} s: mic mean {:>4} dBFS, peak {:>4} dBFS, voice processing {}", (i + 1) / 50, dbfs(s.mic_mean), dbfs(s.mic_peak), s.echo_cancelling);
            levels.push((s.mic_mean, s.echo_cancelling));
        }
        std::thread::sleep((start + std::time::Duration::from_millis(20 * (i + 1))).saturating_duration_since(Instant::now()));
    }
    // The first 2 s of each half (devices opening, echo canceller converging) are left out.
    let half = if toggle { levels.len() / 2 } else { levels.len() };
    for part in levels.chunks(half.max(1)) {
        let rest: Vec<f32> = part.iter().skip(2).map(|l| l.0 * l.0).collect();
        let mean = (rest.iter().sum::<f32>() / rest.len().max(1) as f32).sqrt();
        println!("mean mic level after 2 s: {} dBFS (voice processing {})", dbfs(mean), part.last().is_some_and(|l| l.1));
    }
    Ok(())
}

/// One line of media counters; levels are the loudest 20 ms frame in dBFS (RMS).
fn media_stats(s: &teams_media::Stats) -> String {
    let db = dbfs;
    let a = &s.audio;
    format!(
        "media: udp in {} out {}, wakeups {}, audio in {} ({} B) out {}, other rtp {} | decoded {} fec {} plc {} late {} overflow {} underruns {} | mic peak {} mean {} dBFS{}, rx peak {} dBFS",
        s.udp_in, s.udp_out, s.wakeups, s.audio_in, s.audio_in_bytes, s.audio_out, s.other_rtp_in,
        a.decoded, a.fec, a.concealed, a.late, a.overflow, a.underruns, db(a.mic_peak), db(a.mic_mean), if a.echo_cancelling { " (aec)" } else { "" }, db(a.rx_peak)
    ) + &share_stats(&s.share) + &camera_stats(&s.camera)
}

fn camera_stats(s: &teams_media::camera::CameraStats) -> String {
    if !s.active && s.frames == 0 {
        return String::new();
    }
    format!(
        " | camera{}: captured {} encoded {} (key {}) {} pkts {} KB, dropped {} err {} | PLI/FIR {} requests {} NACK {} RR {} (seq {} of {}) lost {} rtt {} ms | remb {} kbit/s -> target {} kbit/s {} fps",
        if s.active { "" } else { " (off)" }, s.captured, s.frames, s.keyframes, s.packets, s.bytes / 1000, s.dropped, s.encode_errors, s.keyframe_requests, s.requests, s.nacks,
        if s.remote_reports { "yes" } else { "no" }, s.remote_seq, s.last_seq, s.remote_lost, s.rtt_ms, s.remb_bps / 1000, s.target_bps / 1000, s.target_fps
    )
}

fn share_stats(s: &teams_media::ShareStats) -> String {
    if !s.active && s.frames == 0 {
        return String::new();
    }
    format!(
        " | share: captured {} idle {} encoded {} (key {}, refresh {}) {} pkts {} KB, dropped {} err {} | PLI/FIR {} NACK {} RR {} (seq {} of {}) lost {} rtt {} ms | twcc {} remb {} kbit/s -> target {} kbit/s {} fps",
        s.captured, s.idle, s.frames, s.keyframes, s.refreshes, s.packets, s.bytes / 1000, s.dropped, s.encode_errors, s.keyframe_requests, s.nacks,
        if s.remote_reports { "yes" } else { "no" }, s.remote_seq, s.last_seq, s.remote_lost, s.rtt_ms, s.twcc_bps / 1000, s.remb_bps / 1000, s.target_bps / 1000, s.target_fps
    )
}

/// The sharing pipeline without a call: SCK → VideoToolbox → H.264 RTP payloads, at a fixed
/// bitrate (as if the network allowed it). Prints the counters every 5 s.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn share_bench(target: &str, secs: u64, bitrate: Option<u32>, quality: teams_media::share::Quality, ramp: bool, dump: Option<&str>) -> Result<()> {
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use teams_media::{h264, share};
    let source = share_source(target)?;
    let controls = Arc::new(share::Controls::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let capture = teams_media::screen::Capture::start(&source, quality.max_size, controls.clone(), teams_media::share::FrameTx::new(tx, Default::default())).map_err(Error::Other)?;
    let top = share::ceiling(capture.size, quality.max_fps);
    let bitrate = bitrate.unwrap_or(top);
    let fps = |b| share::capped_fps(b, top, quality.max_fps);
    // A live share starts where the media thread's adapter does, before any estimate.
    let first = if ramp { share::Adapter::new(bitrate, quality.max_fps).target().bitrate } else { bitrate };
    controls.bitrate.store(first, Ordering::Relaxed);
    controls.fps.store(fps(first), Ordering::Relaxed);
    println!("share-bench: {} at {}x{}, {} kbit/s, {secs} s (pid {})", source_title(&source), capture.size.0, capture.size.1, bitrate / 1000, std::process::id());
    let mut dump = dump.map(std::fs::File::create).transpose().map_err(|e| Error::Other(e.to_string()))?;
    let start = Instant::now();
    let (mut frames, mut keys, mut bytes, mut packets) = (0u64, 0u64, 0u64, 0u64);
    let mut next = start + std::time::Duration::from_secs(5);
    while start.elapsed().as_secs() < secs {
        if ramp && start.elapsed().as_secs() >= 3 {
            controls.bitrate.store(bitrate, Ordering::Relaxed);
            controls.fps.store(fps(bitrate), Ordering::Relaxed);
        }
        if let Some(why) = capture.stopped() {
            println!("share-bench: capture stopped: {why}");
            break;
        }
        if let Ok(f) = rx.recv_timeout(std::time::Duration::from_millis(100)) {
            packets += h264::packetize(&h264::avcc_nalus(&f.data), 1000).len() as u64;
            if let Some(file) = &mut dump {
                let annex_b: Vec<u8> = h264::avcc_nalus(&f.data).into_iter().flat_map(|n| [&[0, 0, 0, 1][..], n].concat()).collect();
                file.write_all(&annex_b).map_err(|e| Error::Other(e.to_string()))?;
            }
            frames += 1;
            keys += f.keyframe as u64;
            bytes += f.data.len() as u64;
        }
        if Instant::now() >= next {
            next += std::time::Duration::from_secs(5);
            let s = capture.stats();
            let t = start.elapsed().as_secs_f64();
            println!(
                "{t:6.1}s captured {} idle {} encoded {frames} (key {keys}, refresh {}) {packets} pkts, {:.0} kbit/s, {:.1} fps, err {}",
                s.complete.load(Ordering::Relaxed), s.idle.load(Ordering::Relaxed), s.refreshes.load(Ordering::Relaxed), bytes as f64 * 8.0 / t / 1000.0,
                frames as f64 / t, s.encode_errors.load(Ordering::Relaxed)
            );
        }
    }
    drop(capture);
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
type ShareSource = teams_media::screen::Source;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
type ShareSource = String;

/// `display` is the main display; anything else is a window title (substring). Boss's rule
/// for automated runs: only a synthetic window we created (`tools/share-test-window.swift`).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn share_source(target: &str) -> Result<ShareSource> {
    use teams_media::screen::{self, SourceKind};
    if target == screen::SYNTHETIC {
        return Ok(screen::Source::synthetic());
    }
    if !screen::has_permission() && !screen::request_permission() {
        return Err(Error::Other("Screen Recording permission is not granted to this terminal".into()));
    }
    let sources = screen::sources().map_err(Error::Other)?;
    let found = if target == "display" {
        sources.into_iter().find(|s| s.kind == SourceKind::Display)
    } else {
        sources.into_iter().find(|s| s.kind == SourceKind::Window && s.title.contains(target))
    };
    found.ok_or_else(|| Error::Other(format!("no source matches {target:?}")))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn share_source(_: &str) -> Result<ShareSource> {
    Err(Error::Other("sharing needs macOS".into()))
}

/// `--res 1080p|1440p|native` and `--fps 15|30|60` (the app's Screen sharing settings).
/// `--shares N`: stop and start sharing N times in one call (default 1).
fn share_count(args: &[String]) -> u64 {
    args.iter().position(|a| a == "--shares").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(1).clamp(1, 5)
}

fn share_quality(args: &[String]) -> teams_media::share::Quality {
    use teams_media::share::{self, Quality};
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str);
    let max_size = match value("--res") {
        Some("1440p") => share::SIZE_1440P,
        Some("native") => share::SIZE_4K,
        _ => share::SIZE_1080P,
    };
    let max_fps = value("--fps").and_then(|f| f.parse().ok()).unwrap_or(share::MAX_FPS).clamp(share::MIN_FPS, share::MAX_FPS_LIMIT);
    Quality { max_size, max_fps }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_share(m: &teams_media::Running, source: &ShareSource, quality: teams_media::share::Quality) -> std::result::Result<(u32, u32), String> {
    m.start_share(source, quality)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn start_share(_: &teams_media::Running, _: &ShareSource, _: teams_media::share::Quality) -> std::result::Result<(u32, u32), String> {
    Err("sharing needs macOS".into())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn source_title(s: &ShareSource) -> String {
    format!("{:?} {}", s.kind, s.title)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn source_title(s: &ShareSource) -> String {
    s.clone()
}

/// The one dev Meet now (Boss: at most one per task): its join info is kept in
/// `calling::dev_meeting_file()` and rejoined. Creating one is only reached with `--create-new`
/// (checked before the call starts).
async fn dev_meeting(session: &Session, account: &teams_core::session::Account, log: &impl Fn(String)) -> Result<teams_core::calling::MeetingRef> {
    use teams_core::calling::{self, MeetingRef};
    let path = calling::dev_meeting_file();
    let shown = path.display();
    let field = |v: &serde_json::Value, k: &str| v.get(k).and_then(|v| v.as_str()).map(str::to_string);
    if let Ok(text) = std::fs::read_to_string(&path) {
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| Error::Other(format!("{shown}: {e}")))?;
        let thread_id = field(&v, "threadId").ok_or(Error::Other(format!("{shown}: no threadId")))?;
        log(format!("rejoining the dev Meet now from {shown}: {thread_id}"));
        return Ok(MeetingRef {
            thread_id,
            tenant_id: account.tenant.clone(),
            organizer_id: account.oid.clone(),
            meeting_code: field(&v, "meetingCode"),
            passcode: field(&v, "passcode"),
        });
    }
    let m = calling::create_meet_now(session, calling::DEV_MEETING_TOPIC).await?;
    log(format!("MT schedulingService/create -> {} (code {}), saved to {shown}", m.thread_id, m.meeting_code));
    let v = serde_json::json!({"threadId": m.thread_id, "joinUrl": m.join_url, "meetingCode": m.meeting_code, "passcode": m.passcode});
    write_dev_meeting(&path, &v)?;
    Ok(MeetingRef {
        thread_id: m.thread_id,
        tenant_id: account.tenant.clone(),
        organizer_id: account.oid.clone(),
        meeting_code: Some(m.meeting_code),
        passcode: Some(m.passcode),
    })
}

fn write_dev_meeting(path: &std::path::Path, v: &serde_json::Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, serde_json::to_string_pretty(v).unwrap()).map_err(|e| Error::Other(format!("{}: {e}", path.display())))
}

/// Rebuilds the dev meeting file from the existing meeting chat, read-only: the chatsvc
/// conversation list (newest first) gives the thread, `GET /v1/threads/<id>` its join URL.
async fn restore_dev_meeting(out: std::path::PathBuf) -> Result<()> {
    use teams_core::calling;
    let session = Session::restore(http_client())?;
    let list = teams_core::chat::recent_conversations(&session, 200).await?;
    let found = calling::find_meeting_threads(&list, calling::DEV_MEETING_TOPIC);
    let thread_id = found.first().ok_or(Error::Other(format!("no \"{}\" meeting chat in the 200 most recent conversations", calling::DEV_MEETING_TOPIC)))?;
    if found.len() > 1 {
        println!("{} meeting chats named \"{}\"; taking the most recent: {}", found.len(), calling::DEV_MEETING_TOPIC, found.join(", "));
    }
    let v = calling::dev_meeting_from_thread(&teams_core::chat::thread(&session, thread_id).await?)?;
    write_dev_meeting(&out, &v)?;
    println!("wrote {}:\n{}", out.display(), serde_json::to_string_pretty(&v).unwrap());
    Ok(())
}

/// Logs one event of the calling Trouter socket and applies it to the call.
fn print_trouter_event(call: &mut teams_core::calling::Call, at: f32, ev: teams_core::trouter::Event) -> Option<teams_core::calling::CallEvent> {
    let log = |what: String| println!("{at:7.2}s {what}");
    use teams_core::calling::{self, CallEvent};
    use teams_core::trouter::Event;
    let push = match ev {
        Event::Push(p) => {
            // PROBE_CALL_DUMP=<dir>: keep every callback body for analysis (contains ids).
            if let Ok(dir) = std::env::var("PROBE_CALL_DUMP") {
                let name = p.path.split("/callAgent/").nth(1).unwrap_or("root").replace('/', "_");
                let _ = std::fs::write(format!("{dir}/{at:07.2}-{name}.json"), serde_json::to_string_pretty(&p.body).unwrap_or_default());
            }
            p
        }
        other => {
            log(format!("trouter: {other:?}"));
            return None;
        }
    };
    let Some(event) = call.on_callback(&push.path, &push.body) else {
        match calling::parse_root_event(&push.body) {
            Some((evt, payload)) => {
                let mine = payload.get("correlationId").and_then(|v| v.as_str()) == Some(call.chain_id.as_str());
                log(format!("<= evt {evt} ({}){}", match evt { 115 => "ACTIVE_CALL_STARTED", 116 => "NO_ACTIVE_CALLS", _ => "?" },
                    if mine { ", this call" } else { "" }));
            }
            None => log(format!("<= push {}", push.path)),
        }
        return None;
    };
    match &event {
        CallEvent::Accepted(a) => {
            let setup = a.answer_sdp.lines().find(|l| l.starts_with("a=setup:")).unwrap_or("");
            log(format!(
                "<= call/acceptance (acked in the reply): keepalive {} s, {} m-lines, {setup}, ice-lite {}, MP {}, lobby {}",
                a.keepalive_secs,
                a.answer_sdp.matches("\nm=").count(),
                a.answer_sdp.contains("a=ice-lite"),
                a.media_processor.split('/').nth(2).unwrap_or("?"),
                a.lobby,
            ));
            for c in calling::sdp_candidates(&a.answer_sdp) {
                log(format!("     MP candidate {c}"));
            }
        }
        CallEvent::Roster(ps) => {
            log(format!("<= rosterUpdate: {} participants", ps.len()));
            for p in ps {
                let eps: Vec<String> = p
                    .endpoints
                    .iter()
                    .map(|e| {
                        let mine = e.id == call.me.endpoint_id;
                        format!("{}{}{}{}", &e.id[..8.min(e.id.len())], if mine { " (us)" } else { "" },
                            if e.in_call { " in call" } else if e.in_lobby { " in lobby" } else { " gone" },
                            e.muted.map(|m| if m { ", muted" } else { ", unmuted" }).unwrap_or(""))
                    })
                    .collect();
                let hand = p.hand.as_ref().map(|h| format!(" hand raised (rank {})", h.rank)).unwrap_or_default();
                log(format!("     {} [{}] state={}{hand} endpoints: {}", p.name, p.mri, p.state, eps.join("; ")));
            }
            // Our endpoint's streams: what others see of our camera and share (sourceId, direction).
            let ours = push.body.pointer(&format!("/participants/{}/endpoints/{}/call/mediaStreams", call.me.mri, call.me.endpoint_id));
            if let Some(streams) = ours.and_then(|v| v.as_array()) {
                let s: Vec<String> = streams.iter().map(|m| format!("{}:{}:{}", m["type"].as_str().unwrap_or("?"), m["sourceId"], m["direction"].as_str().unwrap_or("?"))).collect();
                log(format!("     our streams: {}", s.join(" ")));
            }
        }
        CallEvent::ConversationUpdate(c) => log(format!("<= conversationUpdate ({}, {} links)", c.conversation_type, c.links.len())),
        CallEvent::Reactions(rs) => {
            for r in rs {
                log(format!("<= reaction {} from {} ({}{})", r.name, r.mri, &r.endpoint_id[..8.min(r.endpoint_id.len())], if r.endpoint_id == call.me.endpoint_id { ", us" } else { "" }));
            }
        }
        CallEvent::Ended { code, sub_code, phrase } => log(format!("<= end: code {code}/{sub_code} {phrase}")),
        CallEvent::Admitted(r) => log(format!("<= admit: {r:?}")),
        CallEvent::Other(kind) => log(format!("<= {kind}")),
    }
    Some(event)
}
