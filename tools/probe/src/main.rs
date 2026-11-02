//! Exercises teams-core against a real account, without the GUI.
//!
//!     probe login [--device]   sign in (webview, or device code)
//!     probe whoami             show account, skypetoken and service hosts
//!     probe logout             forget the stored session
//!     probe gtms [filter]      print regionGtms service hosts
//!     probe get <svc> <path>   raw authenticated GET (svc: chat | csa | mt | graph | url | ams)
//!     probe profile <mri>...   fetch short profiles
//!     probe send <conv> <text>  send a plain-text message (use 48:notes to message yourself)
//!     probe act <conv> <edit|delete|react|unreact|read|typing|quote> <msgid> [text|key]
//!     probe sendimg <conv> <png>  upload an inline image and send it
//!     probe presence [<status>|reset]  show own presence, or set it (Available, Busy, DoNotDisturb, BeRightBack, Away, Offline)
//!     probe search <query>     search messages and people
//!     probe manage <conv> <pin|unpin|mute|unmute>   chat management (personal settings)
//!     probe sections-delete <name>     delete a section by name
//!     probe sections-selftest <conv> <conv>   create/rename/add/reorder/delete a throwaway section
//!     probe nss-selftest <team> <channel>   set a channel to Feed, read back, restore
//!     probe listen [secs]      print real-time Trouter events
//!     probe sync               refresh sidebar (teams, channels, chats) + profiles into the cache
//!     probe chats [n]          list cached chats, most recent first (* = unread)
//!     probe history <n|id> [--older]   sync and print a conversation (n = index from `chats`)

use std::time::Instant;

use teams_core::auth::{self, Pkce, Redirect};
use teams_core::session::{Session, http_client};
use teams_core::csa::Chat;
use teams_core::{Error, Result};
use teams_store::{Store, sync};

fn main() {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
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
            let u = csa::add_folder(&session, &f, "msteams-test").await?;
            f.merge(u);
            let id = f.live().find(|x| x.name == "msteams-test").map(|x| x.id.clone()).ok_or(Error::Other("not created".into()))?;
            let result: Result<()> = async {
                let u = csa::rename_folder(&session, &f, &id, "msteams-test2").await?;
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
        Some("listen") => rt.block_on(listen(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60))),
        Some("chats") => chats(args.get(1).and_then(|n| n.parse().ok()).unwrap_or(30)),
        Some("history") if args.len() >= 2 => rt.block_on(history(&args[1], args.get(2).is_some_and(|a| a == "--older"))),
        Some("profile") => rt.block_on(profiles(&args[1..])),
        Some("get") if args.len() == 3 => rt.block_on(raw_get(&args[1], &args[2])),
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
