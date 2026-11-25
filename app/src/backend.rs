//! Bridge between the gpui UI and the async Teams client.
//!
//! Network and cache work runs on a tokio runtime (reqwest needs it); the UI
//! awaits the returned `JoinHandle`s from gpui tasks, which works across executors.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{Image, ImageFormat, ImageSource, RenderImage};
use teams_core::chat::{self, Message};
use teams_core::csa::Sidebar;
use teams_core::presence::{self, Availability, PresenceBatch};
use teams_core::trouter::{self, Event};
use teams_core::session::SignOut;
use teams_core::{Session, ams, calling, funstuff, teams};
use teams_media::audio::AudioConfig;
use teams_media::share::Quality;
use teams_store::{Store, sync};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

pub type Result<T> = std::result::Result<T, String>;

/// A failed sync, and whether it's worth retrying quietly (`teams_store::Error::is_transient`).
#[derive(Debug)]
pub struct SyncError {
    pub message: String,
    pub transient: bool,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<teams_store::Error> for SyncError {
    fn from(e: teams_store::Error) -> Self {
        SyncError { transient: e.is_transient(), message: e.to_string() }
    }
}

impl From<tokio::task::JoinError> for SyncError {
    fn from(e: tokio::task::JoinError) -> Self {
        SyncError { message: e.to_string(), transient: false }
    }
}

/// Messages shown when a conversation is opened; older ones load on scroll.
pub const VISIBLE_MESSAGES: u32 = 200;

pub struct Backend {
    /// Taken at sign-out, which stops every task (sync, Trouter, presence, downloads).
    rt: Mutex<Option<Runtime>>,
    handle: tokio::runtime::Handle,
    session: Arc<Session>,
    store: Arc<Mutex<Store>>,
    /// Our user's object id (without the `8:orgid:` prefix).
    pub me: String,
    pub my_name: String,
    pub tenant: String,
    /// This client's endpoint id (Trouter registration and presence).
    epid: String,
    /// Our Trouter push address, once connected (presence subscriptions go there).
    surl: Arc<Mutex<Option<String>>>,
    images: Arc<ImageCache>,
    avatars: Arc<AvatarCache>,
    /// The running call's commands, for leaving on SIGTERM/SIGINT.
    active_call: Arc<Mutex<Option<mpsc::UnboundedSender<CallCmd>>>>,
    /// The next call's Trouter, connected while the pre-join screen shows ([`Backend::prepare_call`]).
    call_trouter: Mutex<Option<CallTrouter>>,
    /// The tenant's messaging policy (GIFs, stickers, translation), once fetched.
    policy: Arc<OnceLock<funstuff::Policy>>,
}

/// A change to one chat, from its list row or header (`Backend::manage_chat`).
#[derive(Clone, Debug, PartialEq)]
pub enum ChatOp {
    Mute(bool),
    Hide(bool),
    /// New group chat name.
    Rename(String),
    /// Adds (`true`) or removes a member (MRI); removing ourselves leaves the chat.
    Member(String, bool),
}

/// A change to the chat list sections (CSA conversation folders).
#[derive(Clone, Debug, PartialEq)]
pub enum FolderOp {
    /// Move a chat/channel between sections (`None` = out of any section, i.e. "Chats").
    Move { conv: String, from: Option<String>, to: Option<String> },
    Add(String),
    Rename { folder: String, name: String },
    Delete(String),
    /// New complete order of a section's items.
    Reorder { folder: String, order: Vec<String> },
    Expand { folder: String, expanded: bool },
}

impl FolderOp {
    /// The same change worked out again against `fresh` folders (after another client changed
    /// them): moves start from the chat's current section, a reorder keeps items added
    /// elsewhere (at the end) and drops removed ones. `None` = nothing left to do (already applied).
    fn rebase(&self, fresh: &teams_core::csa::ConversationFolders) -> Option<FolderOp> {
        let folder = |id: &str| fresh.live().find(|f| f.id == id);
        let items = |id: &str| folder(id).map(|f| f.conversation_folder_items.iter().map(|i| i.conversation_id.clone()).collect::<Vec<_>>());
        match self {
            FolderOp::Move { conv, to, .. } => {
                // A chat is in at most one user section (Favorites or custom); system folders are dynamic.
                let from = fresh
                    .live()
                    .filter(|f| !matches!(f.folder_type.as_str(), "RecentChats" | "TeamsAndChannels"))
                    .find(|f| f.conversation_folder_items.iter().any(|i| i.conversation_id == *conv))
                    .map(|f| f.id.clone());
                (from != *to).then(|| FolderOp::Move { conv: conv.clone(), from, to: to.clone() })
            }
            FolderOp::Add(name) => (!fresh.live().any(|f| f.name == *name)).then(|| self.clone()),
            FolderOp::Rename { folder: id, name } => folder(id).filter(|f| f.name != *name).map(|_| self.clone()),
            FolderOp::Delete(id) => folder(id).map(|_| self.clone()),
            FolderOp::Expand { folder: id, expanded } => folder(id).filter(|f| f.is_expanded != Some(*expanded)).map(|_| self.clone()),
            FolderOp::Reorder { folder: id, order } => {
                let current = items(id)?;
                let mut new: Vec<String> = order.iter().filter(|c| current.contains(c)).cloned().collect();
                new.extend(current.iter().filter(|c| !order.contains(c)).cloned());
                (new != current).then(|| FolderOp::Reorder { folder: id.clone(), order: new })
            }
        }
    }
}

/// A message being composed.
#[derive(Default)]
pub struct Draft {
    pub text: String,
    /// People, tags, the team or a channel picked with `@`: their `@Name` in `text` becomes a mention.
    pub mentions: Vec<chat::Mention>,
    /// Raw HTML appended after the text (a GIF or a sticker).
    pub html: String,
    pub images: Vec<PastedImage>,
    /// Uploaded files, `properties.files` entries (`Backend::upload_file`).
    pub files: Vec<serde_json::Value>,
    /// Channel post to reply to.
    pub reply_to: Option<String>,
    /// Message quoted in a chat reply.
    pub quote: Option<chat::Quote>,
    /// Pasted Teams message links shown by their "Sender: preview" text: (text, URL).
    pub links: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct PastedImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What a message action did, for updating the cache.
pub enum Action {
    Edit(String),
    Delete,
    React { key: String, add: bool },
    /// "Save this message" / "Unsave this message" (our hidden `star` reaction).
    Save(bool),
}

/// Real-time changes for the UI, after the cache has been updated.
pub enum UiEvent {
    /// A message was added, edited, reacted to or deleted (already stored).
    /// `new`: a new message (`NewMessage` push); updates come as `MessageUpdate`.
    Message { conv: String, message: Message, new: bool },
    /// Someone is typing (`None` = stopped).
    Typing { conv: String, who: Option<String> },
    /// A member's read position moved: "Seen" may change.
    Horizon { conv: String },
    /// Pushes may have been missed or a chat appeared/changed: resync over REST.
    Resync,
    Online(bool),
    /// The sign-in was revoked or expired for good: show the sign-in screen.
    SignedOut(String),
    /// Other people's presence changed: (mri, availability, activity).
    Presence(Vec<(String, Availability, String)>),
    /// Our own presence (after connecting or changing status).
    MyPresence(Availability, String),
}

/// Sidebar plus display names of chat members (`mri` → name).
#[derive(Clone, Default)]
pub struct SidebarData {
    pub sidebar: Sidebar,
    pub names: HashMap<String, String>,
}

impl Backend {
    /// `image_ready` is signalled whenever a downloaded image becomes available.
    pub fn new(session: Session, image_ready: mpsc::UnboundedSender<()>) -> Result<Arc<Self>> {
        let rt = Runtime::new().map_err(|e| e.to_string())?;
        let account = rt.block_on(session.account());
        let (me, my_name, tenant) = (account.oid, account.name, account.tenant);
        let store = Store::open(&teams_store::default_path()).map_err(|e| e.to_string())?;
        let session = Arc::new(session);
        let avatars = Arc::new(AvatarCache::new(session.clone(), rt.handle().clone(), image_ready.clone(), me.clone()));
        let images = Arc::new(ImageCache::new(session.clone(), rt.handle().clone(), image_ready));
        let policy: Arc<OnceLock<funstuff::Policy>> = Arc::default();
        let (s, p) = (session.clone(), policy.clone());
        rt.spawn(async move {
            match funstuff::policy(&s).await {
                Ok(v) => _ = p.set(v),
                Err(e) => log::warn!("messaging policy: {e}"),
            }
        });
        Ok(Arc::new(Self {
            handle: rt.handle().clone(),
            rt: Mutex::new(Some(rt)),
            session,
            store: Arc::new(Mutex::new(store)),
            me,
            my_name,
            tenant,
            epid: trouter::uuid_v4(),
            surl: Arc::default(),
            images,
            avatars,
            active_call: Arc::default(),
            call_trouter: Mutex::default(),
            policy,
        }))
    }

    fn spawn<F, T>(&self, f: F) -> JoinHandle<T>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        self.handle.spawn(f)
    }

    /// Sends a draft, then syncs the conversation so the new message is cached
    /// (best effort: the next push or resync catches up if that fails).
    pub fn send(&self, conv: String, draft: Draft) -> JoinHandle<Result<()>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let mut out = chat::Outgoing { reply_to: draft.reply_to.clone(), quote: draft.quote.clone(), files: draft.files, ..Default::default() };
            // Pasted message links are their URL in the text (composer tokens); the HTML gets their
            // "Sender: preview" text as the anchor below, like Teams.
            let mut html = teams_core::richtext::compose_html(&draft.text);
            // Picked people whose `@Name` is still in the text become mentions; item ids
            // are numbered by what's actually present so they stay contiguous.
            for m in draft.mentions {
                let needle = format!("@{}", escape_html(&m.display_name));
                if html.contains(&needle) {
                    html = html.replacen(&needle, &chat::mention_html(out.mentions.len(), &m.display_name), 1);
                    out.mentions.push(m);
                }
            }
            html.push_str(&draft.html);
            // A pasted Teams message link goes out as Teams sends it: "Sender: preview...".
            // Only links pasted into this draft, whose text the sender saw: a typed URL never gains a
            // preview of a (maybe private) cached message the sender didn't see.
            html = teams_core::richtext::pretty_message_links(&html, &|url| draft.links.iter().find(|(_, u)| u == url).map(|(label, _)| label.clone()));
            // Dev aid for private instances: log what would be posted, post (and upload) nothing.
            if std::env::var_os("PARLEY_DEBUG_SEND_DRY").is_some() {
                log::info!("send (dry run) to {conv}: {html} ({} images, {} files)", draft.images.len(), out.files.len());
                return Ok(());
            }
            for img in draft.images {
                let (w, h) = display_size(img.width, img.height);
                let up = ams::upload_image(&session, &conv, img.bytes, "image.png").await.map_err(|e| e.to_string())?;
                html.push_str(&ams::image_html(&up, w, h));
                out.ams_refs.push(up.id);
            }
            out.html = html;
            chat::send(&session, &conv, &out).await.map_err(|e| e.to_string())?;
            // The message is posted: a failed refresh must not read as "Not sent" (and invite a resend).
            if let Err(e) = sync::sync_messages(&session, &store, &conv).await {
                log::warn!("sync after send: {e}");
            }
            Ok(())
        })
    }

    /// Uploads a file attached in `conv`'s composer like Teams, and returns its `properties.files`
    /// entry: a channel's goes into its SharePoint folder, a chat's into our OneDrive's "Microsoft
    /// Teams Chat Files", shared with the chat's members. Errors are in plain words, for the chip.
    pub fn upload_file(&self, conv: String, name: String, bytes: Vec<u8>) -> JoinHandle<Result<serde_json::Value>> {
        let (session, store, me) = (self.session.clone(), self.store.clone(), self.me.clone());
        self.spawn(async move {
            if std::env::var_os("PARLEY_DEBUG_SEND_DRY").is_some() {
                log::info!("upload (dry run) of {name} ({} bytes) for {conv}", bytes.len());
                tokio::time::sleep(std::time::Duration::from_secs(4)).await; // long enough to see the chip upload
                return Ok(serde_json::json!({"fileName": name}));
            }
            let sidebar = store.lock().unwrap().sidebar().ok().flatten().unwrap_or_default();
            let result = match sidebar.channel(&conv) {
                Some((team, channel)) => {
                    async {
                        let group = team.group_id().ok_or(teams_core::Error::Other("no group id".into()))?;
                        let folder = teams::files_folder(&session, group, &channel.id).await?;
                        let drive_id = folder.parent_reference.and_then(|p| p.drive_id).unwrap_or_default();
                        let file = teams::upload(&session, &teams::UploadTo::Channel { drive_id, folder_id: folder.id }, &name, bytes).await?;
                        Ok(teams::file_entry(&file, None))
                    }
                    .await
                }
                None => {
                    let members: Vec<String> = sidebar
                        .chats
                        .iter()
                        .find(|c| c.id == conv)
                        .map(|c| c.members.iter().filter_map(|m| m.mri.strip_prefix("8:orgid:")).filter(|oid| *oid != me).map(str::to_string).collect())
                        .unwrap_or_default();
                    async {
                        let file = teams::upload(&session, &teams::UploadTo::Chat, &name, bytes).await?;
                        let link = teams::share_with(&session, &file, &members).await?;
                        Ok(teams::file_entry(&file, Some(&link)))
                    }
                    .await
                }
            };
            result.map_err(|e: teams_core::Error| {
                log::warn!("upload {name}: {e}");
                upload_error(&e)
            })
        })
    }

    /// Edits, deletes or reacts to a message, then re-fetches it into the cache.
    /// What the messaging policy allows; everything off until it's known.
    pub fn policy(&self) -> funstuff::Policy {
        self.policy.get().copied().unwrap_or_default()
    }

    pub fn search_gifs(&self, query: String) -> JoinHandle<Result<Vec<funstuff::Gif>>> {
        let (session, rating) = (self.session.clone(), self.policy().gif_rating);
        self.spawn(async move { funstuff::search_gifs(&session, &query, rating).await.map_err(|e| e.to_string()) })
    }

    /// A team's tags, for `@tag` mentions.
    pub fn tags(&self, team_id: String) -> JoinHandle<Result<Vec<(String, String)>>> {
        let session = self.session.clone();
        self.spawn(async move { funstuff::tags(&session, &team_id).await.map_err(|e| e.to_string()) })
    }

    /// Translates a message into English (`team`: the channel's team id, for channel messages).
    /// `root`: the channel post the message belongs to (itself for a post).
    pub fn translate(&self, conv: String, id: String, root: String, team: Option<String>) -> JoinHandle<Result<String>> {
        let session = self.session.clone();
        self.spawn(async move {
            let place = match &team {
                Some(team_id) => funstuff::Place::Channel { team_id, channel_id: &conv, root: &root },
                None => funstuff::Place::Chat { conversation_id: &conv },
            };
            // shortcut: always into English (the UI's language); use the user's locale once there are others.
            funstuff::translate(&session, place, &id, "en").await.map(|t| t.content).map_err(|e| e.to_string())
        })
    }

    pub fn act(&self, message: Message, action: Action) -> JoinHandle<Result<()>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let conv = message.conversation_id.clone();
            let res = match action {
                Action::Edit(text) => chat::edit(&session, &message, &chat::edited(&message, &text)).await,
                Action::Delete => chat::delete(&session, &conv, &message.id).await,
                Action::React { key, add } => chat::set_reaction(&session, &conv, &message.id, &key, add).await,
                Action::Save(true) => chat::save(&session, &message).await,
                Action::Save(false) => chat::unsave(&session, &conv, &message.id).await,
            };
            res.map_err(|e| e.to_string())?;
            let fresh = chat::get_message(&session, &conv, &message.id).await.map_err(|e| e.to_string())?;
            store.lock().unwrap().upsert_messages(&conv, &[fresh]).map_err(|e| e.to_string())
        })
    }

    /// Fire-and-forget "is typing" notification.
    pub fn typing(&self, conv: String) {
        // The dry run (screenshots in real chats) must not show us typing either.
        if std::env::var_os("PARLEY_DEBUG_SEND_DRY").is_some() {
            return;
        }
        let session = self.session.clone();
        self.spawn(async move {
            if let Err(e) = chat::send_typing(&session, &conv).await {
                log::debug!("typing: {e}");
            }
        });
    }

    /// Marks the whole Activity feed read (read receipt on its newest item).
    pub fn mark_activity_read(&self) {
        save_read_before(&self.store.lock().unwrap(), sync::now_ms());
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            // Like Teams: the "0;now;0" bookmark is what marks every item read.
            if let Err(e) = chat::clear_unread_bookmark(&session, teams_core::activity::FEED).await {
                log::warn!("mark activity read: {e}");
            }
            let newest = store.lock().unwrap().messages(teams_core::activity::FEED, 1).ok().and_then(|mut m| m.pop());
            if let Some(mut m) = newest {
                m.conversation_id = teams_core::activity::FEED.to_string();
                if let Err(e) = chat::mark_read(&session, teams_core::activity::FEED, &m).await {
                    log::warn!("mark activity read: {e}");
                }
            }
        });
    }

    /// Marks one activity item read on the server and in the cache.
    pub fn mark_activity_item_read(&self, id: String) {
        // Cache first: a feed push rebuilds the list from the cache and must not show it unread again.
        mark_cached_read(&mut self.store.lock().unwrap(), &id);
        let session = self.session.clone();
        self.spawn(async move {
            if let Err(e) = chat::set_message_read(&session, teams_core::activity::FEED, &id).await {
                log::warn!("mark activity item read: {e}");
            }
        });
    }

    /// The feed's mark-all bookmark as last known (saved), for the first draw.
    pub fn cached_activity_read_before(&self) -> i64 {
        read_before(&self.store.lock().unwrap())
    }

    /// Items that arrived before this time are read (the feed's mark-all bookmark), from the
    /// server and saved; the saved value if the request fails.
    pub fn activity_read_before(&self) -> JoinHandle<Option<i64>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            match chat::conversation_properties(&session, teams_core::activity::FEED).await {
                Ok(props) => {
                    if let Some(ms) = teams_core::activity::read_before_ms(&props) {
                        save_read_before(&store.lock().unwrap(), ms);
                    }
                }
                Err(e) => log::warn!("activity bookmark: {e}"),
            }
            Some(read_before(&store.lock().unwrap()))
        })
    }

    /// Newest call log seen (saved), for the first draw of the missed-calls badge.
    pub fn cached_calls_seen(&self) -> i64 {
        calls_seen(&self.store.lock().unwrap())
    }

    /// Newest call log seen: Teams' `consumptionhorizon` on `48:calllogs` or ours, whichever
    /// is newer. Read-only: we never write the call history's horizon.
    pub fn calls_seen(&self) -> JoinHandle<i64> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            match chat::conversation_properties(&session, teams_core::calls::CALL_LOGS).await {
                Ok(props) => {
                    if let Some(id) = teams_core::calls::horizon_id(&props) {
                        save_calls_seen(&store.lock().unwrap(), id);
                    }
                }
                Err(e) => log::warn!("call log horizon: {e}"),
            }
            calls_seen(&store.lock().unwrap())
        })
    }

    /// Opening the Calls tab clears the badge here only.
    pub fn mark_calls_seen(&self, id: i64) {
        save_calls_seen(&self.store.lock().unwrap(), id);
    }

    /// Display names by MRI: cached profiles, then one middle-tier lookup for the rest.
    pub fn names(&self, mris: Vec<String>) -> JoinHandle<Result<HashMap<String, String>>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let mut names = HashMap::new();
            let mut missing = Vec::new();
            for mri in mris {
                match store.lock().unwrap().profile(&mri).ok().flatten().and_then(|p| p.display_name) {
                    Some(name) => {
                        names.insert(mri, name);
                    }
                    None => missing.push(mri),
                }
            }
            // Only people: phone numbers (`4:`) have no profile.
            missing.retain(|m| m.starts_with("8:"));
            if !missing.is_empty() {
                let fetched = teams_core::mt::fetch_short_profiles(&session, &missing).await.map_err(|e| e.to_string())?;
                store.lock().unwrap().upsert_profiles(&fetched, sync::now_ms()).map_err(|e| e.to_string())?;
                names.extend(fetched.into_iter().filter_map(|p| Some((p.mri, p.display_name?))));
            }
            Ok(names)
        })
    }

    /// Fire-and-forget read receipt up to `message`.
    pub fn mark_read(&self, message: Message) {
        // Screenshot runs open chats without marking them read on the live account.
        if std::env::var_os("PARLEY_DEBUG_SEND_DRY").is_some() {
            return;
        }
        let session = self.session.clone();
        self.spawn(async move {
            if let Err(e) = chat::mark_read(&session, &message.conversation_id, &message).await {
                log::warn!("mark read: {e}");
            }
        });
    }

    /// Our own read position in a conversation (its `consumptionhorizon` message id; 0 if never read).
    pub fn my_horizon(&self, conv: String) -> JoinHandle<Result<i64>> {
        let session = self.session.clone();
        self.spawn(async move {
            let props = chat::conversation_properties(&session, &conv).await.map_err(|e| e.to_string())?;
            Ok(teams_core::calls::horizon_id(&props).unwrap_or(0))
        })
    }

    /// Members' read positions in a chat (for "Seen" / "Seen by").
    pub fn read_horizons(&self, conv: String) -> JoinHandle<Result<Vec<chat::Horizon>>> {
        let session = self.session.clone();
        self.spawn(async move { chat::consumption_horizons(&session, &conv).await.map_err(|e| e.to_string()) })
    }

    /// Downloads an image attachment's original (AMS `imgpsh_fullsize`), e.g. for the clipboard.
    pub fn fetch_image(&self, url: String) -> JoinHandle<Result<Image>> {
        let session = self.session.clone();
        self.spawn(async move {
            let bytes = ams::fetch(&session, &url).await.map_err(|e| e.to_string())?;
            let format = sniff_format(&bytes).ok_or("not an image")?;
            if !within_decode_budget(&bytes) {
                return Err("image too large".into());
            }
            Ok(Image::from_bytes(format, bytes))
        })
    }

    /// Saves an image attachment's original to ~/Downloads as `name`, or `name (1)`… if taken.
    pub fn save_image(&self, url: String, name: String) -> JoinHandle<Result<std::path::PathBuf>> {
        let session = self.session.clone();
        self.spawn(async move {
            let bytes = ams::fetch(&session, &url).await.map_err(|e| e.to_string())?;
            let format = sniff_format(&bytes).ok_or("not an image")?;
            let name = image_file_name(&name, format);
            let dir = dirs::download_dir().ok_or("no Downloads folder")?;
            save_numbered(&dir, &name, &bytes)
        })
    }

    /// Starts the Trouter push channel; events arrive after the cache is updated.
    pub fn start_realtime(&self) -> mpsc::UnboundedReceiver<UiEvent> {
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (tr_tx, mut tr_rx) = mpsc::unbounded_channel();
        self.spawn(trouter::run(self.session.clone(), self.epid.clone(), tr_tx));
        let (store, session, epid, surl_slot, me) =
            (self.store.clone(), self.session.clone(), self.epid.clone(), self.surl.clone(), self.me.clone());
        self.spawn(async move {
            while let Some(event) = tr_rx.recv().await {
                let ui = match event {
                    Event::Connected { surl } => {
                        *surl_slot.lock().unwrap() = Some(surl.clone());
                        let _ = ui_tx.send(UiEvent::Online(true));
                        tokio::spawn(setup_presence(session.clone(), store.clone(), epid.clone(), surl, me.clone(), ui_tx.clone()));
                        UiEvent::Resync
                    }
                    Event::MessageLoss => UiEvent::Resync,
                    Event::Disconnected(_) => UiEvent::Online(false),
                    Event::SignedOut(reason) => UiEvent::SignedOut(reason),
                    Event::Push(push) if push.is_presence() => {
                        let batch: PresenceBatch = serde_json::from_value(push.body).unwrap_or_default();
                        let mut others = Vec::new();
                        for u in batch.presence {
                            if u.mri.ends_with(&me) {
                                let _ = ui_tx.send(UiEvent::MyPresence(u.presence.availability, u.presence.activity));
                            } else {
                                others.push((u.mri, u.presence.availability, u.presence.activity));
                            }
                        }
                        if others.is_empty() {
                            continue;
                        }
                        UiEvent::Presence(others)
                    }
                    Event::Push(push) => match handle_push(&store, push).await {
                        Some(ui) => ui,
                        None => continue,
                    },
                };
                if ui_tx.send(ui).is_err() {
                    break;
                }
            }
        });
        ui_rx
    }

    /// Sets the status picked by the user (`None` = reset to automatic), then reads it back.
    pub fn set_status(&self, status: Option<Availability>) -> JoinHandle<Result<(Availability, String)>> {
        let (session, epid, me) = (self.session.clone(), self.epid.clone(), self.me.clone());
        self.spawn(async move {
            presence::force_availability(&session, &epid, status).await.map_err(|e| e.to_string())?;
            own_presence(&session, &epid, &me).await
        })
    }

    /// Reports whether the user is at the keyboard (Teams turns this into Away after a while).
    pub fn report_idle(&self, idle: bool) {
        let (session, epid) = (self.session.clone(), self.epid.clone());
        self.spawn(async move {
            let (a, activity) = if idle { (Availability::Away, "Away") } else { (Availability::Available, "Available") };
            if let Err(e) = presence::report_endpoint(&session, &epid, a, activity).await {
                log::warn!("presence report: {e}");
            }
        });
    }

    /// Subscribes to presence of someone not covered yet (e.g. a new chat partner).
    pub fn watch_presence(&self, mris: Vec<String>) {
        let Some(surl) = self.surl.lock().unwrap().clone() else { return };
        let (session, epid) = (self.session.clone(), self.epid.clone());
        self.spawn(async move {
            if let Err(e) = presence::subscribe(&session, &epid, &surl, &mris, false).await {
                log::warn!("presence subscribe: {e}");
            }
        });
    }

    /// Moves a chat between sections (`Some((from, to))`, folder ids, `None` = "Chats")
    /// and/or mutes/unmutes it, then refreshes the sidebar.
    pub fn manage_chat(
        &self,
        conv: String,
        section: Option<(Option<String>, Option<String>)>,
        op: Option<ChatOp>,
        folders: Option<teams_core::csa::ConversationFolders>,
    ) -> JoinHandle<Result<SidebarData>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            if let (Some((from, to)), Some(folders)) = (section, folders.as_ref()) {
                teams_core::csa::move_item(&session, folders, &conv, from.as_deref(), to.as_deref()).await.map_err(|e| e.to_string())?;
            }
            let done = match &op {
                Some(ChatOp::Mute(mute)) => chat::set_muted(&session, &conv, *mute).await,
                Some(ChatOp::Hide(hide)) => chat::set_hidden(&session, &conv, *hide).await,
                Some(ChatOp::Rename(topic)) => chat::set_topic(&session, &conv, topic).await,
                Some(ChatOp::Member(mri, add)) => chat::set_member(&session, &conv, mri, *add).await,
                None => Ok(()),
            };
            done.map_err(|e| e.to_string())?;
            let sidebar = sync::sync_sidebar(&session, &store).await.map_err(|e| e.to_string())?;
            Ok(with_names(&store.lock().unwrap(), sidebar))
        })
    }

    /// Applies a section change, then refreshes the sidebar from the server.
    pub fn folder_op(&self, op: FolderOp, folders: teams_core::csa::ConversationFolders) -> JoinHandle<Result<SidebarData>> {
        use teams_core::csa;
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let apply = async |op: &FolderOp, folders: &csa::ConversationFolders| {
                let s = &*session;
                match op {
                    FolderOp::Move { conv, from, to } => csa::move_item(s, folders, conv, from.as_deref(), to.as_deref()).await,
                    FolderOp::Add(name) => csa::add_folder(s, folders, name).await,
                    FolderOp::Rename { folder, name } => csa::rename_folder(s, folders, folder, name).await,
                    FolderOp::Delete(folder) => csa::delete_folder(s, folders, folder).await,
                    FolderOp::Reorder { folder, order } => csa::reorder_folder(s, folders, folder, order).await,
                    FolderOp::Expand { folder, expanded } => csa::set_folder_expanded(s, folders, folder, *expanded).await,
                }
            };
            let changed = match apply(&op, &folders).await {
                Ok(changed) => Some(changed),
                // Rejected by the server, usually a stale folderHierarchyVersion (changed in another
                // client): redo the change against fresh folders, once. Network errors aren't retried:
                // the first attempt may have gone through (a second Add would duplicate the section).
                Err(first @ teams_core::Error::Status(..)) => {
                    log::warn!("folder op {op:?} failed ({first}); retrying with fresh folders");
                    let fresh = csa::sidebar(&session).await.map_err(|e| e.to_string())?.conversation_folders.unwrap_or_default();
                    match op.rebase(&fresh) {
                        Some(op) => Some(apply(&op, &fresh).await.map_err(|e| format!("{e} (first attempt: {first})"))?),
                        None => None,
                    }
                }
                Err(e) => return Err(e.to_string()),
            };
            // Collapse/expand: the response holds the changed folder and the new version, so
            // merge it into the cached sidebar instead of a full resync.
            if let (FolderOp::Expand { .. }, Some(changed)) = (&op, changed) {
                let store = store.lock().unwrap();
                let mut sidebar = store.sidebar().map_err(|e| e.to_string())?.unwrap_or_default();
                sidebar.conversation_folders.get_or_insert_default().merge(changed);
                store.save_sidebar(&sidebar).map_err(|e| e.to_string())?;
                return Ok(with_names(&store, sidebar));
            }
            let sidebar = sync::sync_sidebar(&session, &store).await.map_err(|e| e.to_string())?;
            Ok(with_names(&store.lock().unwrap(), sidebar))
        })
    }

    pub fn set_channel_notifications(
        &self,
        team: String,
        channel: String,
        settings: teams_core::notifications::ChannelNotifications,
    ) -> JoinHandle<Result<()>> {
        let session = self.session.clone();
        self.spawn(async move {
            teams_core::notifications::set_channel(&session, &team, &channel, &settings).await.map_err(|e| e.to_string())
        })
    }

    /// Runs a teams-core call on the runtime (team pages: files, members, join/leave).
    pub fn call<T, F>(&self, f: impl FnOnce(Arc<Session>) -> F) -> JoinHandle<Result<T>>
    where
        F: Future<Output = teams_core::Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        let fut = f(self.session.clone());
        self.spawn(async move { fut.await.map_err(|e| e.to_string()) })
    }

    /// Downloads a channel file to ~/Downloads as `name`, or `name (1)`… if taken.
    pub fn save_drive_item(&self, drive: String, item: String, name: String) -> JoinHandle<Result<std::path::PathBuf>> {
        let session = self.session.clone();
        self.spawn(async move {
            let bytes = teams_core::teams::download(&session, &drive, &item).await.map_err(|e| e.to_string())?;
            let dir = dirs::download_dir().ok_or("no Downloads folder")?;
            save_numbered(&dir, &name, &bytes)
        })
    }

    /// Marks a chat unread from its newest cached message (or clears the unread bookmark).
    pub fn set_unread(&self, conv: String, unread: bool) -> JoinHandle<Result<()>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            if !unread {
                return chat::clear_unread_bookmark(&session, &conv).await.map_err(|e| e.to_string());
            }
            let newest = store.lock().unwrap().messages(&conv, 1).map_err(|e| e.to_string())?.pop();
            let newest = match newest {
                Some(m) => m,
                None => chat::latest(&session, &conv, 1, 1).await.map_err(|e| e.to_string())?.messages.pop().ok_or("empty chat")?,
            };
            chat::mark_unread(&session, &conv, &newest).await.map_err(|e| e.to_string())
        })
    }

    /// "Mark as unread" from one message on (the message "…" menu).
    pub fn mark_unread_from(&self, message: Message) -> JoinHandle<Result<()>> {
        let session = self.session.clone();
        self.spawn(async move { chat::mark_unread(&session, &message.conversation_id, &message).await.map_err(|e| e.to_string()) })
    }

    /// Forwards `message` into `target` (a chat or channel) under an optional note.
    pub fn forward(&self, message: Message, target: String, note: String) -> JoinHandle<Result<()>> {
        let session = self.session.clone();
        self.spawn(async move { chat::forward(&session, &message, &target, &note).await.map_err(|e| e.to_string()) })
    }

    /// Saved messages (copies; `Starred::of` points at each original), newest save first.
    pub fn saved(&self) -> JoinHandle<Result<Vec<Message>>> {
        let session = self.session.clone();
        self.spawn(async move { chat::saved(&session).await.map_err(|e| e.to_string()) })
    }

    /// Unsaves a message from the Saved list (no need to have it loaded).
    pub fn unsave(&self, conv: String, id: String) -> JoinHandle<Result<()>> {
        let session = self.session.clone();
        self.spawn(async move { chat::unsave(&session, &conv, &id).await.map_err(|e| e.to_string()) })
    }

    /// A chat's pinned messages, newest pin first (from the cache when we have them).
    pub fn pinned(&self, conv: String) -> JoinHandle<Result<Vec<Message>>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let ids = teams_core::csa::pinbar(&session, &conv).await.map_err(|e| e.to_string())?.pinned_messages();
            let mut out = Vec::new();
            for id in ids {
                let cached = store.lock().unwrap().message(&conv, &id).ok().flatten();
                let message = match cached {
                    Some(m) => m,
                    None => chat::get_message(&session, &conv, &id).await.map_err(|e| e.to_string())?,
                };
                if !message.is_deleted() {
                    out.push(message);
                }
            }
            Ok(out)
        })
    }

    /// Pins a message in a chat for everyone in it, or unpins it.
    pub fn set_message_pinned(&self, conv: String, id: String, pin: bool) -> JoinHandle<Result<()>> {
        let session = self.session.clone();
        self.spawn(async move { teams_core::csa::set_message_pinned(&session, &conv, &id, pin).await.map_err(|e| e.to_string()) })
    }

    pub fn search_people(&self, query: String) -> JoinHandle<Result<Vec<teams_core::search::PersonHit>>> {
        let session = self.session.clone();
        self.spawn(async move { teams_core::search::people(&session, &query, 6).await.map_err(|e| e.to_string()) })
    }

    /// Full search: people, messages and files at once.
    pub fn search(&self, query: String) -> JoinHandle<Result<crate::search::Results>> {
        let session = self.session.clone();
        self.spawn(async move {
            let (people, messages, files) = tokio::join!(
                teams_core::search::people(&session, &query, 20),
                teams_core::search::messages(&session, &query, 25),
                teams_core::search::files(&session, &query, 25)
            );
            Ok(crate::search::Results {
                people: people.unwrap_or_default(),
                messages: messages.map_err(|e| e.to_string())?,
                files: files.unwrap_or_default(),
            })
        })
    }

    /// Quick message suggestions while typing in the top search bar.
    pub fn suggest(&self, query: String) -> JoinHandle<Result<Vec<teams_core::search::MessageHit>>> {
        let session = self.session.clone();
        self.spawn(async move { teams_core::search::messages(&session, &query, 5).await.map_err(|e| e.to_string()) })
    }

    /// Calendar events overlapping `[from, to)` (RFC 3339 UTC).
    pub fn calendar(&self, from: String, to: String) -> JoinHandle<Result<Vec<teams_core::calendar::Event>>> {
        let session = self.session.clone();
        self.spawn(async move { teams_core::calendar::view(&session, &from, &to).await.map_err(|e| e.to_string()) })
    }

    /// Profile from the cache, fetched from the middle tier when missing.
    pub fn profile(&self, mri: String) -> JoinHandle<Result<Option<teams_core::mt::Profile>>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            // Sync stores nameless placeholders for users it couldn't resolve; ask again for a card.
            if let Some(p) = store.lock().unwrap().profile(&mri).ok().flatten().filter(|p| p.display_name.is_some()) {
                return Ok(Some(p));
            }
            let fetched = teams_core::mt::fetch_short_profiles(&session, std::slice::from_ref(&mri)).await.map_err(|e| e.to_string())?;
            store.lock().unwrap().upsert_profiles(&fetched, sync::now_ms()).map_err(|e| e.to_string())?;
            Ok(fetched.into_iter().next())
        })
    }

    /// Starts a call (M11): its own calling Trouter socket, the join, then media on the
    /// MP's answer. Updates arrive on `updates`; the call always ends with
    /// [`CallUpdate::Ended`], after our leave when we were in.
    /// `quality`: the screen sharing caps (Settings → Screen sharing); `camera`: the saved
    /// camera (`None` = the system default). The camera starts off; `muted`: join muted (the
    /// pre-join screen's mic off), so no mic audio is ever sent before an unmute.
    /// `controls`: the live audio controls (volume, mute cue), kept in `CallHandle::audio`.
    /// The pre-join screen opened: the calling Trouter connects now, so Join doesn't wait for
    /// it (0.3–0.9 s). Kept until a call starts or [`Self::unprepare_call`].
    pub fn prepare_call(&self) {
        let mut slot = self.call_trouter.lock().unwrap();
        if slot.is_none() {
            *slot = Some(self.new_call_trouter());
        }
    }

    /// The pre-join screen was cancelled: the prepared Trouter goes, with its registration.
    pub fn unprepare_call(&self) {
        if let Some(t) = self.call_trouter.lock().unwrap().take() {
            let session = self.session.clone();
            self.spawn(async move { t.close(&session).await });
        }
    }

    fn new_call_trouter(&self) -> CallTrouter {
        let (tx, events) = mpsc::unbounded_channel();
        let epid = trouter::uuid_v4();
        let task = self.spawn(trouter::run_as(self.session.clone(), epid.clone(), &calling::TROUTER, tx));
        CallTrouter { epid, events, task }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_call(&self, target: CallTarget, audio: AudioConfig, controls: Arc<teams_media::audio::Controls>, muted: bool, quality: Quality, camera: Option<String>, updates: mpsc::UnboundedSender<CallUpdate>) -> CallHandle {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let me = calling::Me {
            mri: format!("8:orgid:{}", self.me),
            display_name: self.my_name.clone(),
            endpoint_id: trouter::uuid_v4(),
            participant_id: trouter::uuid_v4(),
        };
        let session = self.session.clone();
        *self.active_call.lock().unwrap() = Some(cmd_tx.clone());
        let active = self.active_call.clone();
        let preview = teams_media::camera::PreviewSlot::default();
        let webcam = Webcam { device: camera, preview: preview.clone() };
        // Video in (§16): the decode thread wakes the call screen, at most once per drawn frame.
        let wake = updates.clone();
        let video = teams_media::video::VideoFrames::new(move || {
            let _ = wake.send(CallUpdate::Frames);
        });
        let endpoint_id = me.endpoint_id.clone();
        let frames = video.clone();
        let live = controls.clone();
        let t0 = std::time::Instant::now();
        let tr = self.call_trouter.lock().unwrap().take().unwrap_or_else(|| self.new_call_trouter());
        self.spawn(async move {
            let _done = done_tx;
            let r = run_call(session, tr, me, target, audio, live, muted, quality, frames, webcam, cmd_rx, &updates, t0).await;
            *active.lock().unwrap() = None;
            if let Err(e) = &r {
                log::info!("call: ended: {e}");
            }
            let _ = updates.send(CallUpdate::Ended(r.err()));
        });
        CallHandle { cmd: cmd_tx, done: done_rx, video, endpoint_id, preview, audio: controls }
    }

    pub fn settings(&self) -> crate::settings::Settings {
        let json = self.store.lock().unwrap().get_kv("settings").ok().flatten();
        json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &crate::settings::Settings) {
        let json = serde_json::to_string(settings).unwrap_or_default();
        if let Err(e) = self.store.lock().unwrap().set_kv("settings", &json) {
            log::warn!("save settings: {e}");
        }
    }

    /// The emoji picker's Recent list, newest first (kept apart from `settings`, which the
    /// shell saves from its own copy).
    pub fn recent_emoji(&self) -> Vec<String> {
        let json = self.store.lock().unwrap().get_kv("recent_emoji").ok().flatten();
        json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    pub fn save_recent_emoji(&self, recent: &[String]) {
        let json = serde_json::to_string(recent).unwrap_or_default();
        if let Err(e) = self.store.lock().unwrap().set_kv("recent_emoji", &json) {
            log::warn!("save recent emoji: {e}");
        }
    }

    /// Profile picture for `mri`, if downloaded; starts the download otherwise.
    pub fn avatar(&self, mri: &str, name: &str) -> Option<Arc<Image>> {
        if !mri.starts_with("8:") {
            return None; // bots, connectors, phone numbers
        }
        self.avatars.get(mri, teams_core::mt::Picture::Person { mri: mri.into(), name: name.into() })
    }

    /// A person's picture file in the cache (notifications attach it); starts the download when
    /// there is none yet. `None` for no picture or not downloaded yet.
    pub fn avatar_file(&self, mri: &str, name: &str) -> Option<std::path::PathBuf> {
        self.avatar(mri, name)?;
        self.avatars.path(mri).filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
    }

    /// Merged picture of a group chat (cache key: the conversation id).
    pub fn group_avatar(&self, conv: &str, members: Vec<(String, String)>) -> Option<Arc<Image>> {
        (!members.is_empty()).then(|| self.avatars.get(conv, teams_core::mt::Picture::Group { members })).flatten()
    }

    pub fn team_avatar(&self, group_id: &str, name: &str) -> Option<Arc<Image>> {
        self.avatars.get(&format!("team:{group_id}"), teams_core::mt::Picture::Team { group_id: group_id.into(), name: name.into() })
    }

    pub fn images(&self) -> Arc<ImageCache> {
        self.images.clone()
    }

    /// Instant, from the local cache.
    pub fn cached_sidebar(&self) -> Option<SidebarData> {
        let store = self.store.lock().unwrap();
        let sidebar = store.sidebar().ok()??;
        Some(with_names(&store, sidebar))
    }

    pub fn sync_sidebar(&self) -> JoinHandle<std::result::Result<SidebarData, SyncError>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let sidebar = sync::sync_sidebar(&session, &store).await?;
            Ok(with_names(&store.lock().unwrap(), sidebar))
        })
    }

    /// Teams' anchor text for a message link, when the message is in the local cache.
    pub fn link_label(&self, url: &str) -> Option<String> {
        crate::links::label(url, |c, id| self.store.lock().unwrap().message(c, id).ok().flatten())
    }

    /// Instant, from the local cache. Oldest first.
    pub fn cached_messages(&self, conv: &str) -> Vec<Message> {
        self.store.lock().unwrap().messages(conv, VISIBLE_MESSAGES).unwrap_or_default()
    }

    /// Instant, from the local cache: the newest `limit` messages, oldest first.
    pub fn cached_window(&self, conv: &str, limit: u32) -> Vec<Message> {
        self.store.lock().unwrap().messages(conv, limit).unwrap_or_default()
    }

    /// Window size (at least `limit`) that reaches back to message `ms`, from the cache.
    pub fn window_reaching(&self, conv: &str, ms: i64, limit: u32) -> u32 {
        let n = self.store.lock().unwrap().count_since(conv, ms).unwrap_or(0);
        limit.max(n)
    }

    /// Fetches new messages, then returns the updated window (oldest first).
    pub fn sync_messages(&self, conv: String, limit: u32) -> JoinHandle<std::result::Result<Vec<Message>, SyncError>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            sync::sync_messages(&session, &store, &conv).await?;
            Ok(store.lock().unwrap().messages(&conv, limit)?)
        })
    }

    /// Loads one older page; returns the enlarged window, or `None` at the beginning.
    pub fn load_older(&self, conv: String, limit: u32) -> JoinHandle<Result<Option<Vec<Message>>>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let n = sync::load_older(&session, &store, &conv).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(None);
            }
            store.lock().unwrap().messages(&conv, limit + n as u32).map(Some).map_err(|e| e.to_string())
        })
    }
}

impl Backend {
    /// Signs out: stops every task, closes the cache, deletes the Keychain item and the local
    /// data (`SignOut`), then puts `settings` back into a fresh cache. The caller has left the
    /// call. Later calls on this backend do nothing (their tasks are cancelled).
    pub fn sign_out(&self, settings: &crate::settings::Settings) -> Result<()> {
        if let Some(rt) = self.rt.lock().unwrap().take() {
            rt.shutdown_background();
        }
        // SQLite deletes its -wal by path on close: close it before the files go.
        *self.store.lock().unwrap() = Store::open_in_memory().map_err(|e| e.to_string())?;
        SignOut::real().run().map_err(|e| e.to_string())?;
        let store = Store::open(&teams_store::default_path()).map_err(|e| e.to_string())?;
        store.set_kv("settings", &serde_json::to_string(settings).unwrap_or_default()).map_err(|e| e.to_string())
    }

    /// SIGTERM and SIGINT (a `kill`, Ctrl-C in a terminal) leave the call before exiting;
    /// window close and quit go through `CallHandle::leave_blocking`.
    pub fn exit_on_signal(&self) {
        let active = self.active_call.clone();
        self.spawn(async move {
            use tokio::signal::unix::{SignalKind, signal};
            let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else { return };
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            let cmd = active.lock().unwrap().clone();
            if let Some(cmd) = cmd {
                let _ = cmd.send(CallCmd::Leave);
                for _ in 0..30 {
                    if active.lock().unwrap().is_none() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
            std::process::exit(0);
        });
    }
}

pub enum CallTarget {
    /// The echo bot's test call (creates no meeting chat).
    EchoTest,
    Meeting(calling::MeetingRef),
}

pub enum CallUpdate {
    /// ICE and DTLS are up: we are in the call.
    Connected,
    /// The roster, with every delta merged.
    Roster(Vec<calling::Participant>),
    /// We started or stopped talking (mic level, unmuted).
    Speaking(bool),
    AudioError(String),
    /// We started sharing this source (`Some`) or stopped (`None`).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Sharing(Option<teams_media::screen::Source>),
    /// Sharing could not start, or stopped by itself (the window closed...).
    ShareError(String),
    /// Our camera is on (sending, the server told) or off.
    Camera(bool),
    /// The camera could not start (permission, device busy, the server refused).
    CameraError(String),
    /// New video frames are in `CallHandle::video`.
    Frames,
    /// Which receive line (mid) carries each subscribed video `sourceId`.
    VideoLines(HashMap<u32, String>),
    /// The roster audio `sourceId`s talking now.
    Talking(Vec<u32>),
    /// Raising or lowering our hand failed (the roster still has the server's state).
    HandFailed,
    /// Someone else's reaction (ours come back too and are left out: the screen shows them at once).
    Reaction(calling::Reaction),
    /// We wait in the meeting's lobby (`true`) or were let in (`false`).
    Lobby(bool),
    /// Admitting someone from the lobby failed.
    AdmitError(String),
    /// The call is over; `Some` = why, when it was not our own leave.
    Ended(Option<String>),
}

enum CallCmd {
    Mute(bool),
    Processing(teams_media::audio::Processing),
    /// The mic and speaker (cpal ids, `None` = the system default).
    Devices(Option<String>, Option<String>),
    /// The camera used from its next start (`AVCaptureDevice.uniqueID`).
    CameraDevice(Option<String>),
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Share(Option<teams_media::screen::Source>),
    Camera(bool),
    /// The cameras and the share the call screen shows.
    Video(Vec<teams_core::video::Want>, Option<teams_core::video::Want>),
    /// Raise (`true`) or lower our hand.
    Hand(bool),
    /// A meeting reaction, by wire name (`calling::REACTIONS`).
    React(&'static str),
    /// Let these lobby participants (`(mri, name)`) in; `None` = everyone.
    Admit(Option<Vec<(String, String)>>),
    Leave,
}

/// Our camera in a call: the saved device and the self-preview it fills.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct Webcam {
    device: Option<String>,
    preview: teams_media::camera::PreviewSlot,
}

/// Commands to a running call. Dropping it leaves the call too.
pub struct CallHandle {
    cmd: mpsc::UnboundedSender<CallCmd>,
    /// Disconnects once the call task has left and cleaned up.
    done: std::sync::mpsc::Receiver<()>,
    /// Our camera's newest mirrored frame while it is on.
    preview: teams_media::camera::PreviewSlot,
    /// Received video frames, by receive line.
    pub video: Arc<teams_media::video::VideoFrames>,
    /// Ours in the roster (our other devices are other endpoints of the same MRI).
    pub endpoint_id: String,
    /// Speaker volume, mute cue and the mic level, shared with the media thread.
    pub audio: Arc<teams_media::audio::Controls>,
}

impl CallHandle {
    pub fn set_muted(&self, muted: bool) {
        let _ = self.cmd.send(CallCmd::Mute(muted));
    }

    pub fn leave(&self) {
        let _ = self.cmd.send(CallCmd::Leave);
    }

    /// Echo cancellation and noise suppression, applied live.
    pub fn set_processing(&self, p: teams_media::audio::Processing) {
        let _ = self.cmd.send(CallCmd::Processing(p));
    }

    /// Another mic and speaker, switched live.
    pub fn set_devices(&self, mic: Option<String>, speaker: Option<String>) {
        let _ = self.cmd.send(CallCmd::Devices(mic, speaker));
    }

    /// The camera for its next start (turn it off and on to switch a running one).
    pub fn set_camera_device(&self, id: Option<String>) {
        let _ = self.cmd.send(CallCmd::CameraDevice(id));
    }

    /// Share a display or window (`Some`), or stop sharing (`None`).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn share(&self, source: Option<teams_media::screen::Source>) {
        let _ = self.cmd.send(CallCmd::Share(source));
    }

    /// Camera on or off (`CallUpdate::Camera` confirms).
    pub fn set_camera(&self, on: bool) {
        let _ = self.cmd.send(CallCmd::Camera(on));
    }

    pub fn preview(&self) -> &teams_media::camera::PreviewSlot {
        &self.preview
    }

    /// Shows these cameras and this share: the call subscribes, keeps and frees receive lines.
    pub fn show_video(&self, cameras: Vec<teams_core::video::Want>, share: Option<teams_core::video::Want>) {
        let _ = self.cmd.send(CallCmd::Video(cameras, share));
    }

    /// Raise or lower our hand (the roster confirms; `CallUpdate::HandFailed` if not).
    pub fn set_hand(&self, raised: bool) {
        let _ = self.cmd.send(CallCmd::Hand(raised));
    }

    pub fn react(&self, name: &'static str) {
        let _ = self.cmd.send(CallCmd::React(name));
    }

    /// Organiser: let these lobby participants (`(mri, name)`) in, or everyone (`None`).
    pub fn admit(&self, who: Option<Vec<(String, String)>>) {
        let _ = self.cmd.send(CallCmd::Admit(who));
    }

    /// Leaves and waits, at most [`LEAVE_TIMEOUT`], until the server has our leave: for
    /// window close and quit, where the process may end right after.
    pub fn leave_blocking(&self) {
        self.leave();
        let _ = self.done.recv_timeout(LEAVE_TIMEOUT);
    }
}

/// How long quit and window close wait for a call to be left (hangup sent, media stopped).
const LEAVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Sends source requests (§16): as MCP `sr` on the data channel (`media`, queued there until
/// the MP's `ack`), or over HTTP when MCP is unavailable (`None`).
async fn send_requests(
    session: &Session,
    c: &calling::Call,
    media: Option<&teams_media::Running>,
    stream_ids: &HashMap<String, u32>,
    requests: Vec<teams_core::video::Request>,
) {
    for r in requests {
        let Some(&msid) = stream_ids.get(&r.mid) else { continue };
        match media {
            Some(m) => m.send_mcp(teams_core::video::sr_message(&r, msid)),
            None => {
                if let Err(e) = teams_core::video::send_request(session, c, &r, msid).await {
                    log::warn!("call: video request mid {}: {e}", r.mid);
                }
            }
        }
        log::info!("call: video mid {} <- source {:?} ({} MB/frame)", r.mid, r.source, r.max_fs);
    }
}

/// One call, start to end. Whatever happens in [`call_loop`] (error, server end, leave
/// command, handle dropped), we leave if we joined, stop media and unregister.
#[allow(clippy::too_many_arguments)]
async fn run_call(
    session: Arc<Session>,
    tr: CallTrouter,
    me: calling::Me,
    target: CallTarget,
    audio: AudioConfig,
    controls: Arc<teams_media::audio::Controls>,
    muted: bool,
    quality: Quality,
    video: Arc<teams_media::video::VideoFrames>,
    mut webcam: Webcam,
    mut cmds: mpsc::UnboundedReceiver<CallCmd>,
    updates: &mpsc::UnboundedSender<CallUpdate>,
    t0: std::time::Instant,
) -> Result<()> {
    let CallTrouter { epid, events: mut tr_rx, task: trouter_task } = tr;
    let mut call = None;
    let mut running = None;
    let r = call_loop(&session, me, target, audio, controls, muted, quality, video, &mut webcam, &mut cmds, &mut tr_rx, &mut call, &mut running, updates, t0).await;
    if let Some(c) = call.as_ref().filter(|c: &&calling::Call| c.conversation.is_some()) {
        match c.leave(&session).await {
            Ok(()) => log::info!("call: left"),
            Err(e) => log::warn!("call: leave failed: {e}"),
        }
    }
    if let Some(m) = running.take() {
        let _ = tokio::task::spawn_blocking(move || m.stop()).await;
    }
    trouter_task.abort();
    if let Err(e) = trouter::unregister(&session, &epid).await {
        log::debug!("call: registrar DELETE failed: {e}");
    }
    r
}

#[allow(clippy::too_many_arguments)]
async fn call_loop(
    session: &Arc<Session>,
    me: calling::Me,
    target: CallTarget,
    audio: AudioConfig,
    controls: Arc<teams_media::audio::Controls>,
    mut muted: bool,
    #[allow(unused_variables)] quality: Quality,
    video: Arc<teams_media::video::VideoFrames>,
    webcam: &mut Webcam,
    cmds: &mut mpsc::UnboundedReceiver<CallCmd>,
    tr_rx: &mut mpsc::UnboundedReceiver<Event>,
    call: &mut Option<calling::Call>,
    running: &mut Option<teams_media::Running>,
    updates: &mpsc::UnboundedSender<CallUpdate>,
    t0: std::time::Instant,
) -> Result<()> {
    use std::time::Duration;
    use teams_core::calling::CallEvent;
    let err = |e: teams_core::Error| e.to_string();
    // Join timing (`RUST_LOG=join=info`): ms since Join now.
    let mark = |step: &str| log::info!(target: "join", "+{} ms {step}", t0.elapsed().as_millis());
    // The devices open beside the signalling (seconds with Voice Processing IO), muted from the start.
    controls.muted.store(muted, std::sync::atomic::Ordering::Relaxed);
    let mut opening = Some(teams_media::audio::Opening::start(audio, controls.clone()));

    let surl = tokio::time::timeout(Duration::from_secs(20), connected_surl(tr_rx))
        .await
        .map_err(|_| "calling Trouter: no connection in 20 s".to_string())??;
    mark("calling Trouter registered");
    // str0m owns the host candidate socket, the ICE credentials and the DTLS certificate.
    let sock = calling::host_candidate_socket().map_err(|e| e.to_string())?;
    let mut params = calling::OfferParams::new(sock.local_addr().map_err(|e| e.to_string())?.ip(), 0, String::new());
    let mut media = teams_media::Media::new(sock, params.audio_ssrc, (params.share_ssrc, params.share_rtx_ssrc), (params.camera_ssrc, params.camera_rtx_ssrc()))?;
    let local = media.local();
    (params.port, params.ufrag, params.pwd, params.fingerprint) = (local.addr.port(), local.ufrag, local.pwd, local.fingerprint);
    let offer = calling::offer_sdp(&params);
    let c = call.insert(calling::Call::new(me, &surl));
    mark("offer ready");

    let mut add = None;
    let mut roster = Vec::new();
    match &target {
        CallTarget::Meeting(m) => {
            c.open_meeting(session, m).await.map_err(err)?;
            mark("epconv answered");
            let joined = c.join_meeting(session, m, &offer).await.map_err(err)?;
            mark("conversationController join answered");
            if !joined.is_empty() {
                let _ = updates.send(CallUpdate::Roster(joined.iter().filter(|p| p.present()).cloned().collect()));
            }
            roster = joined.into_iter().filter(|p| p.present()).collect();
        }
        CallTarget::EchoTest => {
            c.start_test_call(session, &offer).await.map_err(err)?;
            // In the background: it only returns once our media is up.
            let url = c.conversation.as_ref().and_then(|c| c.link("addParticipantAndModality")).ok_or("no addParticipantAndModality link")?.to_string();
            let body = calling::add_bot_body(&c.me, &c.cb, calling::ECHO_BOT);
            let (session, chain) = (session.clone(), c.chain_id.clone());
            add = Some(tokio::spawn(async move { calling::post(&session, &chain, &url, &body).await.map(drop) }));
        }
    }

    let mut media = Some(media.with_video(video.clone()));
    // We wait in the lobby (§20): from `call/acceptance`, then our endpoint in the roster.
    let mut in_lobby = false;
    let mut subs = teams_core::video::Subscriptions::default();
    // Each receive line's `x-source-streamid` (from the answer), and the screen's last wish.
    let mut stream_ids: HashMap<String, u32> = HashMap::new();
    let mut wanted = None;
    // MCP failed: source requests go over HTTP (accepted, but the MP was not seen to act on it).
    let mut http = false;
    let (media_tx, mut media_rx) = mpsc::unbounded_channel();
    let mut keepalive: Option<tokio::time::Interval> = None;
    // Our raised hand's state id, for lowering it.
    let mut hand: Option<String> = None;
    // The camera device opening (its label for the log), off the loop.
    let mut camera_start: Option<(String, tokio::task::JoinHandle<std::result::Result<(), String>>)> = None;
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                Some(CallCmd::Mute(on)) => {
                    muted = on;
                    if let Some(m) = running.as_ref() {
                        m.set_muted(muted);
                    }
                    match c.update_endpoint_state(session, Some(muted)).await {
                        Ok(()) => log::info!("call: muted {muted}"),
                        Err(e) => log::warn!("call: mute: {e}"),
                    }
                }
                // Before media is up, through the controls the opening devices share.
                Some(CallCmd::Processing(p)) => {
                    controls.set_processing(p);
                    log::info!("call: audio processing {p:?}");
                }
                Some(CallCmd::Devices(mic, speaker)) => *controls.devices.lock().unwrap() = Some((mic, speaker)),
                Some(CallCmd::CameraDevice(id)) => webcam.device = id,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Some(CallCmd::Share(Some(source))) => {
                    let started = match running.as_ref() {
                        Some(m) => m.start_share(&source, quality),
                        None => Err("not connected yet".into()),
                    };
                    match started {
                        Ok(_) => match c.start_sharing(session).await {
                            Ok(()) => {
                                log::info!("call: sharing {:?} {}", source.kind, source.title);
                                let _ = updates.send(CallUpdate::Sharing(Some(source)));
                            }
                            Err(e) => {
                                running.as_ref().inspect(|m| m.stop_share());
                                let _ = updates.send(CallUpdate::ShareError(e.to_string()));
                            }
                        },
                        Err(e) => {
                            let _ = updates.send(CallUpdate::ShareError(e));
                        }
                    }
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Some(CallCmd::Share(None)) => {
                    running.as_ref().inspect(|m| m.stop_share());
                    if let Err(e) = c.stop_sharing(session).await {
                        log::warn!("call: stop sharing: {e}");
                    }
                    let _ = updates.send(CallUpdate::Sharing(None));
                }
                Some(CallCmd::Camera(true)) if camera_start.is_none() => {
                    // The device opens on a blocking thread (about 1 s): pushes (the roster) keep flowing.
                    let source = teams_media::webcam::Source::pick(webcam.device.as_deref());
                    match running.as_ref() {
                        Some(m) => {
                            let (start, preview, label) = (m.camera_start(), webcam.preview.clone(), format!("{source:?}"));
                            camera_start = Some((label, tokio::task::spawn_blocking(move || start.run(&source, preview))));
                        }
                        None => {
                            let _ = updates.send(CallUpdate::CameraError("not connected yet".into()));
                        }
                    }
                }
                Some(CallCmd::Camera(true)) => {}
                Some(CallCmd::Camera(false)) => {
                    // A camera still opening is let finish, so the stop comes after its start.
                    if let Some((_, opening)) = camera_start.take() {
                        let _ = opening.await;
                    }
                    // The device stops first: the light goes out even if the server is slow.
                    running.as_ref().inspect(|m| m.stop_camera());
                    if let Err(e) = c.stop_camera(session).await {
                        log::warn!("call: camera off: {e}");
                    }
                    log::info!("call: camera off");
                    let _ = updates.send(CallUpdate::Camera(false));
                }
                Some(CallCmd::Video(cameras, share)) => {
                    wanted = Some((cameras, share));
                    let requests = wanted.as_ref().filter(|_| !stream_ids.is_empty()).map(|(cams, share)| subs.update(cams, *share)).unwrap_or_default();
                    send_requests(session, c, running.as_ref().filter(|_| !http), &stream_ids, requests).await;
                    let _ = updates.send(CallUpdate::VideoLines(subs.lines().map(|(m, s)| (s, m.to_string())).collect()));
                }
                Some(CallCmd::Hand(true)) => match c.raise_hand(session).await {
                    Ok(id) => hand = Some(id),
                    Err(e) => {
                        log::warn!("call: raise hand: {e}");
                        let _ = updates.send(CallUpdate::HandFailed);
                    }
                },
                Some(CallCmd::Hand(false)) => {
                    // Raised here, or from another of our devices (the hand is per user).
                    let id = hand.take().or_else(|| roster.iter().find(|p| p.mri == c.me.mri).and_then(|p| Some(p.hand.as_ref()?.state_id.clone())));
                    let r = match id {
                        Some(id) => c.lower_hand(session, &id).await,
                        None => Ok(()),
                    };
                    if let Err(e) = r {
                        log::warn!("call: lower hand: {e}");
                        let _ = updates.send(CallUpdate::HandFailed);
                    }
                }
                Some(CallCmd::React(name)) => {
                    if let Err(e) = c.react(session, name).await {
                        log::warn!("call: reaction {name}: {e}");
                    }
                }
                Some(CallCmd::Admit(who)) => {
                    let r = match &who {
                        Some(who) => c.admit(session, who).await,
                        None => c.admit_all(session).await,
                    };
                    if let Err(e) = r {
                        log::warn!("call: admit: {e}");
                        let _ = updates.send(CallUpdate::AdmitError(e.to_string()));
                    }
                }
                Some(CallCmd::Leave) | None => return Ok(()),
            },
            r = async { (&mut camera_start.as_mut().unwrap().1).await }, if camera_start.is_some() => {
                let (source, _) = camera_start.take().unwrap();
                mark("camera device started");
                match r.map_err(|e| e.to_string()).and_then(|r| r) {
                    Ok(()) => match c.start_camera(session).await {
                        Ok(()) => {
                            mark("camera on (server told)");
                            log::info!("call: camera on ({source})");
                            let _ = updates.send(CallUpdate::Camera(true));
                        }
                        Err(e) => {
                            running.as_ref().inspect(|m| m.stop_camera());
                            let _ = updates.send(CallUpdate::CameraError(e.to_string()));
                        }
                    },
                    Err(e) => {
                        let _ = updates.send(CallUpdate::CameraError(e));
                    }
                }
            }
            r = async { add.as_mut().unwrap().await }, if add.is_some() => {
                add = None;
                r.map_err(|e| e.to_string())?.map_err(|e| format!("adding the echo bot: {e}"))?;
            }
            ev = tr_rx.recv() => match ev {
                Some(Event::Push(push)) => match c.on_callback(&push.path, &push.body) {
                    Some(CallEvent::Accepted(a)) => {
                        mark("call/acceptance (MP answer)");
                        if a.lobby && !in_lobby {
                            in_lobby = true;
                            let _ = updates.send(CallUpdate::Lobby(true));
                        }
                        if let Some((m, opening)) = media.take().zip(opening.take()) {
                            let answer = teams_media::msdp::parse_answer(&a.answer_sdp)?;
                            let tx = media_tx.clone();
                            let m = running.insert(m.start(&answer, opening, controls.clone(), move |ev| {
                                let _ = tx.send(ev);
                            })?);
                            mark("media thread started");
                            // Joining muted: silence from the first frame.
                            m.set_muted(muted);
                            stream_ids = answer.media.iter().filter_map(|l| Some((l.mid.clone(), l.stream_id?))).collect();
                            let requests = wanted.as_ref().map(|(cams, share)| subs.update(cams, *share)).unwrap_or_default();
                            send_requests(session, c, running.as_ref(), &stream_ids, requests).await;
                            let _ = updates.send(CallUpdate::VideoLines(subs.lines().map(|(m, s)| (s, m.to_string())).collect()));
                        }
                        if a.keepalive_secs > 0 {
                            let every = Duration::from_secs(a.keepalive_secs);
                            keepalive = Some(tokio::time::interval_at(tokio::time::Instant::now() + every, every));
                        }
                    }
                    Some(CallEvent::Roster(delta)) => {
                        mark("rosterUpdate");
                        calling::merge_roster(&mut roster, delta);
                        // Someone else started presenting: the MP already stopped forwarding ours.
                        if c.share_taken_over(&roster) {
                            log::info!("call: sharing taken over by another presenter");
                            #[cfg(any(target_os = "macos", target_os = "linux"))]
                            running.as_ref().inspect(|m| m.stop_share());
                            if let Err(e) = c.stop_sharing(session).await {
                                log::warn!("call: stop sharing: {e}");
                            }
                            #[cfg(any(target_os = "macos", target_os = "linux"))]
                            let _ = updates.send(CallUpdate::Sharing(None));
                            let _ = updates.send(CallUpdate::ShareError("someone else started presenting".into()));
                        }
                        let _ = updates.send(CallUpdate::Roster(roster.clone()));
                        if let Some(lobby) = calling::self_in_lobby(&roster, &c.me.mri, &c.me.endpoint_id).filter(|l| *l != in_lobby) {
                            log::info!("call: {}", if lobby { "waiting in the lobby" } else { "admitted from the lobby" });
                            in_lobby = lobby;
                            let _ = updates.send(CallUpdate::Lobby(lobby));
                        }
                    }
                    Some(CallEvent::Reactions(rs)) => {
                        for r in rs.into_iter().filter(|r| r.endpoint_id != c.me.endpoint_id) {
                            let _ = updates.send(CallUpdate::Reaction(r));
                        }
                    }
                    Some(CallEvent::Admitted(Err(e))) => {
                        log::warn!("call: admit failed: {e}");
                        let _ = updates.send(CallUpdate::AdmitError(e));
                    }
                    Some(CallEvent::Ended { code, sub_code, phrase }) => return Err(calling::end_reason(code, sub_code, &phrase)),
                    Some(CallEvent::Other(kind)) if kind == "call/controlVideoStreaming" => {
                        // The MP asks our camera or share for layers (each sends one: its caps apply).
                        for (source, params) in calling::control_video_streaming(&push.body) {
                            log::info!("call: controlVideoStreaming for source {source}: {params:?}");
                            if let Some(m) = running.as_ref() {
                                m.video_request(source, params.iter().map(|p| teams_media::camera::Layer::parse(p)).collect());
                            }
                        }
                    }
                    _ => {}
                },
                Some(Event::SignedOut(e)) => return Err(e),
                Some(_) => {}
                None => return Err("calling Trouter stopped".into()),
            },
            Some(ev) = media_rx.recv() => match ev {
                teams_media::MediaEvent::Connected { .. } => {
                    mark("ICE + DTLS connected: the call screen shows the call");
                    let _ = updates.send(CallUpdate::Connected);
                    // The post-join endpoint state, like the web client; muted if we joined muted.
                    if let Err(e) = c.update_endpoint_state(session, muted.then_some(true)).await {
                        log::warn!("call: endpoint state: {e}");
                    }
                    mark("post-join endpoint state sent");
                }
                teams_media::MediaEvent::Speaking(on) => {
                    let _ = updates.send(CallUpdate::Speaking(on));
                }
                teams_media::MediaEvent::AudioError(e) => {
                    let _ = updates.send(CallUpdate::AudioError(e));
                }
                teams_media::MediaEvent::ShareStopped(why) => {
                    if let Err(e) = c.stop_sharing(session).await {
                        log::warn!("call: stop sharing: {e}");
                    }
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    let _ = updates.send(CallUpdate::Sharing(None));
                    let _ = updates.send(CallUpdate::ShareError(format!("Sharing stopped: {why}")));
                }
                teams_media::MediaEvent::Closed(e) => return Err(format!("media: {e}")),
                teams_media::MediaEvent::Stats(s) => log::debug!("call media: {s:?}"),
                teams_media::MediaEvent::VideoStats(v) => log::info!("call video: {v:?}"),
                teams_media::MediaEvent::Talking(t) => {
                    let _ = updates.send(CallUpdate::Talking(t));
                }
                teams_media::MediaEvent::Mcp(teams_media::mcp::McpEvent::Ready(caps)) => log::info!("call: MCP ready, the MP receives {caps:?}"),
                teams_media::MediaEvent::Mcp(teams_media::mcp::McpEvent::Unavailable(why)) => {
                    if !http {
                        log::warn!("call: MCP unavailable ({why}); video requests over HTTP");
                        http = true;
                        send_requests(session, c, None, &stream_ids, subs.all()).await;
                    }
                }
                teams_media::MediaEvent::Ice(_) => {}
            },
            _ = async { keepalive.as_mut().unwrap().tick().await }, if keepalive.is_some() => {
                if let Err(e) = c.keepalive(session).await {
                    log::warn!("call: keepalive: {e}");
                }
            }
        }
    }
}

/// A call's own Trouter (calling client, `SkypeSpaces`), started at Join or ahead of it.
struct CallTrouter {
    epid: String,
    events: mpsc::UnboundedReceiver<Event>,
    task: JoinHandle<()>,
}

impl CallTrouter {
    async fn close(self, session: &Session) {
        self.task.abort();
        if let Err(e) = trouter::unregister(session, &self.epid).await {
            log::debug!("call: registrar DELETE failed: {e}");
        }
    }
}

/// Our push address once the socket is up. A Trouter prepared earlier may have reconnected
/// meanwhile: the newest connection counts, not one that dropped since.
async fn connected_surl(events: &mut mpsc::UnboundedReceiver<Event>) -> Result<String> {
    let mut surl = None;
    loop {
        match events.recv().await {
            Some(Event::Connected { surl: s }) => surl = Some(s),
            Some(Event::Disconnected(_)) => surl = None,
            Some(Event::SignedOut(e)) => return Err(e),
            Some(_) => {}
            None => return Err("calling Trouter stopped".to_string()),
        }
        if events.is_empty() {
            if let Some(s) = surl.take() {
                return Ok(s);
            }
        }
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// An upload failure in plain words, for the file's chip.
fn upload_error(e: &teams_core::Error) -> String {
    match e {
        teams_core::Error::Status(_, 401 | 403, _) => "You don't have permission to upload here".into(),
        teams_core::Error::Status(_, 413, _) => "This file is too large".into(),
        teams_core::Error::Status(_, 507, _) => "Your OneDrive is full".into(),
        teams_core::Error::Http(_) => "Couldn't upload: check your connection".into(),
        _ => "Couldn't upload this file".into(),
    }
}

/// Inline images are shown at most 250 px tall (like Teams), keeping the aspect ratio.
fn display_size(w: u32, h: u32) -> (u32, u32) {
    const MAX_H: u32 = 250;
    if h <= MAX_H || h == 0 { (w, h) } else { (w * MAX_H / h, MAX_H) }
}

/// After (re)connecting: announce this endpoint, subscribe to chat members' presence,
/// and read our own status.
async fn setup_presence(
    session: Arc<Session>,
    store: Arc<Mutex<Store>>,
    epid: String,
    surl: String,
    me: String,
    ui_tx: mpsc::UnboundedSender<UiEvent>,
) {
    if let Err(e) = presence::report_endpoint(&session, &epid, Availability::Available, "Available").await {
        log::warn!("presence endpoint: {e}");
    }
    let mut people: Vec<String> = {
        let store = store.lock().unwrap();
        let chats = store.sidebar().ok().flatten().map(|s| s.chats).unwrap_or_default();
        chats.into_iter().flat_map(|c| c.members).map(|m| m.mri).filter(|m| m.starts_with("8:") && !m.ends_with(&me)).collect()
    };
    people.sort();
    people.dedup();
    if let Err(e) = presence::subscribe(&session, &epid, &surl, &people, true).await {
        log::warn!("presence subscribe: {e}");
    }
    match own_presence(&session, &epid, &me).await {
        Ok((a, activity)) => {
            let _ = ui_tx.send(UiEvent::MyPresence(a, activity));
        }
        Err(e) => log::warn!("own presence: {e}"),
    }
}

async fn own_presence(session: &Session, epid: &str, me: &str) -> Result<(Availability, String)> {
    let mri = format!("8:orgid:{me}");
    let list = presence::get(session, epid, &[mri]).await.map_err(|e| e.to_string())?;
    let p = list.into_iter().next().map(|u| u.presence).unwrap_or_default();
    Ok((p.availability, p.activity))
}

async fn handle_push(store: &Mutex<Store>, push: trouter::Push) -> Option<UiEvent> {
    let push = push.event()?;
    match push.resource_type.as_str() {
        "NewMessage" | "MessageUpdate" => {
            let conv = push.conversation_id()?;
            let mut message: Message = serde_json::from_value(push.resource).ok()?;
            message.conversation_id = conv.clone();
            match message.message_type.as_str() {
                "Control/Typing" => Some(UiEvent::Typing { conv, who: message.display_name.or(Some(String::new())) }),
                "Control/ClearTyping" => Some(UiEvent::Typing { conv, who: None }),
                "ThreadActivity/MemberConsumptionHorizonUpdate" => {
                    log::debug!("horizon push {conv}: {}", message.content);
                    Some(UiEvent::Horizon { conv })
                }
                _ if message.is_control() => None,
                _ => {
                    if let Err(e) = store.lock().unwrap().upsert_messages(&conv, std::slice::from_ref(&message)) {
                        log::warn!("store push: {e}");
                    }
                    Some(UiEvent::Message { conv, message, new: push.resource_type == "NewMessage" })
                }
            }
        }
        // New chats, renames, membership changes: the sidebar needs a refresh.
        "ConversationUpdate" | "ThreadUpdate" => Some(UiEvent::Resync),
        _ => None,
    }
}

const READ_BEFORE_KEY: &str = "activity_read_before";

/// Saved mark-all bookmark of the Activity feed (0 = none yet).
fn read_before(store: &Store) -> i64 {
    store.get_kv(READ_BEFORE_KEY).ok().flatten().and_then(|j| j.parse().ok()).unwrap_or(0)
}

/// Keeps the newest bookmark: ours (mark all here) or the server's (mark all elsewhere).
fn save_read_before(store: &Store, ms: i64) {
    if ms > read_before(store) {
        let _ = store.set_kv(READ_BEFORE_KEY, &ms.to_string());
    }
}

const CALLS_SEEN_KEY: &str = "calls_seen";

/// Newest call log id seen, here or in Teams (0 = none yet).
fn calls_seen(store: &Store) -> i64 {
    store.get_kv(CALLS_SEEN_KEY).ok().flatten().and_then(|j| j.parse().ok()).unwrap_or(0)
}

fn save_calls_seen(store: &Store, id: i64) {
    if id > calls_seen(store) {
        let _ = store.set_kv(CALLS_SEEN_KEY, &id.to_string());
    }
}

/// Sets `isread` on a cached Activity item.
fn mark_cached_read(store: &mut Store, id: &str) {
    let feed = teams_core::activity::FEED;
    let cached = store.messages(feed, 200).ok().and_then(|ms| ms.into_iter().find(|m| m.id == id));
    if let Some(mut m) = cached {
        m.properties["isread"] = "true".into();
        let _ = store.upsert_messages(feed, &[m]);
    }
}

fn with_names(store: &Store, sidebar: Sidebar) -> SidebarData {
    let mut names = HashMap::new();
    for m in sidebar.chats.iter().flat_map(|c| &c.members) {
        if names.contains_key(&m.mri) {
            continue;
        }
        if let Some(name) = store.profile(&m.mri).ok().flatten().and_then(|p| p.display_name) {
            names.insert(m.mri.clone(), name);
        }
    }
    SidebarData { sidebar, names }
}

/// Largest image we download for message content.
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// Image loading for message content: AMS images with our skypetoken, other
/// http(s) images (GIFs, CDN emoji, previews) as plain requests. gpui's own
/// loader has no HTTP client, so every remote image goes through here.
pub struct ImageCache {
    session: Arc<Session>,
    rt: tokio::runtime::Handle,
    ready: mpsc::UnboundedSender<()>,
    /// Decoded by us (not gpui's asset cache, which never lets go), so evicted ones can be freed.
    images: Mutex<Images<Arc<RenderImage>>>,
    /// The image viewer's current image and its neighbours, outside the budget: the viewer
    /// says what to keep every frame ([`Self::keep_viewer`]), so closing it frees them all.
    viewer: Mutex<Images<Arc<RenderImage>>>,
    /// Viewer decodes run one at a time: each briefly holds the full-size original's pixels.
    viewer_decode: Mutex<()>,
    /// Evicted images whose GPU textures the UI thread still has to drop ([`Self::take_released`]).
    released: Mutex<Vec<Arc<RenderImage>>>,
    placeholder: Arc<Image>,
}

/// Memory budgets: decoded pixels for message images (as much again sits in GPU memory), about
/// a screenful at display size plus a margin; encoded bytes for avatars (small).
const IMAGES_BUDGET: usize = 48 * 1024 * 1024;
/// An image drawn this recently is on screen: it is never evicted (the budget may overshoot),
/// as dropping it would only download it again on the next frame.
const ON_SCREEN: std::time::Duration = std::time::Duration::from_secs(1);
const AVATARS_BUDGET: usize = 50 * 1024 * 1024;
/// A failed download is tried again after this long (e.g. after a network drop).
const RETRY_FAILED_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
/// Avatar downloads running at once (scrolling a long chat list asks for hundreds).
const AVATAR_DOWNLOADS: usize = 6;

enum Slot<T> {
    Loading,
    Failed(std::time::Instant),
    /// No picture (avatars), or not a format we can show.
    Missing,
    Ready(T, usize),
}

/// In-memory images by key: failed downloads are retried after [`RETRY_FAILED_AFTER`], and
/// the least recently used images are dropped once their bytes exceed the budget.
struct Images<T> {
    slots: HashMap<String, (Slot<T>, u64)>,
    bytes: usize,
    budget: usize,
    clock: u64,
    /// When each loaded image was last asked for, and how long that keeps it from eviction.
    seen: HashMap<String, std::time::Instant>,
    on_screen: std::time::Duration,
}

impl<T: Clone> Images<T> {
    fn new(budget: usize) -> Self {
        Self { slots: HashMap::new(), bytes: 0, budget, clock: 0, seen: HashMap::new(), on_screen: std::time::Duration::ZERO }
    }

    fn with_on_screen(mut self, on_screen: std::time::Duration) -> Self {
        self.on_screen = on_screen;
        self
    }

    /// The image for `key` if loaded, and whether the caller should (re)start its download
    /// (the key is then marked loading).
    fn get(&mut self, key: &str, now: std::time::Instant) -> (Option<T>, bool) {
        self.clock += 1;
        match self.slots.get_mut(key) {
            Some((Slot::Ready(img, _), used)) => {
                *used = self.clock;
                if !self.on_screen.is_zero() {
                    self.seen.insert(key.to_string(), now);
                }
                (Some(img.clone()), false)
            }
            Some((Slot::Failed(at), _)) if now.duration_since(*at) >= RETRY_FAILED_AFTER => {
                self.slots.insert(key.to_string(), (Slot::Loading, self.clock));
                (None, true)
            }
            Some(_) => (None, false),
            None => {
                self.slots.insert(key.to_string(), (Slot::Loading, self.clock));
                (None, true)
            }
        }
    }

    /// Stores `img`; returns the images dropped to stay within budget (and one it replaced).
    /// A key no longer wanted (forgotten while it loaded) isn't stored: `img` comes straight back.
    fn ready(&mut self, key: &str, img: T, size: usize) -> Vec<T> {
        if !self.slots.contains_key(key) {
            return vec![img];
        }
        self.clock += 1;
        let mut dropped = Vec::new();
        if let Some((Slot::Ready(old, old_size), _)) = self.slots.insert(key.to_string(), (Slot::Ready(img, size), self.clock)) {
            self.bytes -= old_size;
            dropped.push(old);
        }
        self.bytes += size;
        while self.bytes > self.budget {
            let Some(oldest) = self
                .slots
                .iter()
                .filter(|(k, (slot, _))| matches!(slot, Slot::Ready(..)) && k.as_str() != key)
                .filter(|(k, _)| !self.seen.get(k.as_str()).is_some_and(|t| t.elapsed() < self.on_screen))
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.seen.remove(&oldest);
            if let Some((Slot::Ready(img, size), _)) = self.slots.remove(&oldest) {
                self.bytes -= size;
                dropped.push(img);
            }
        }
        dropped
    }

    /// Drops every entry (loaded or loading) whose key isn't in `keep`; returns the loaded ones.
    fn retain(&mut self, keep: &[String]) -> Vec<T> {
        let gone: Vec<String> = self.slots.keys().filter(|k| !keep.contains(k)).cloned().collect();
        let mut dropped = Vec::new();
        for k in gone {
            self.seen.remove(&k);
            if let Some((Slot::Ready(img, size), _)) = self.slots.remove(&k) {
                self.bytes -= size;
                dropped.push(img);
            }
        }
        dropped
    }

    /// Keeps an image already shown (e.g. a stale avatar whose refresh failed).
    fn failed(&mut self, key: &str, now: std::time::Instant) {
        if !matches!(self.slots.get(key), Some((Slot::Ready(..), _))) {
            self.slots.insert(key.to_string(), (Slot::Failed(now), self.clock));
        }
    }

    fn missing(&mut self, key: &str) {
        if let Some((Slot::Ready(_, size), _)) = self.slots.insert(key.to_string(), (Slot::Missing, self.clock)) {
            self.bytes -= size;
        }
    }
}

/// 1×1 transparent PNG shown while an image downloads.
const PLACEHOLDER_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
    0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
    0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e,
    0xab, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

impl ImageCache {
    fn new(session: Arc<Session>, rt: tokio::runtime::Handle, ready: mpsc::UnboundedSender<()>) -> Self {
        Self {
            session,
            rt,
            ready,
            images: Mutex::new(Images::new(IMAGES_BUDGET).with_on_screen(ON_SCREEN)),
            viewer: Mutex::new(Images::new(usize::MAX)),
            viewer_decode: Mutex::new(()),
            released: Mutex::new(Vec::new()),
            placeholder: Arc::new(Image::from_bytes(ImageFormat::Png, PLACEHOLDER_PNG.to_vec())),
        }
    }

    /// Image source for a URL in message HTML. Remote images download in the
    /// background; the view is re-rendered once they arrive.
    /// One larger than [`SHOWN_MAX_PX`] on a side is downscaled first (GIFs stay animated): gpui
    /// keeps every image it has drawn decoded for good, so a 12 MP screenshot shown in a
    /// 670 pt bubble would cost ~100 MB of RAM and GPU memory.
    pub fn resolve(self: &Arc<Self>, url: &str) -> ImageSource {
        self.load(url, SHOWN_MAX_PX, false)
    }

    /// An image for the viewer at most `max_px` on a side, kept until [`Self::keep_viewer`] lets it go.
    pub fn resolve_view(self: &Arc<Self>, url: &str, max_px: u32) -> ImageSource {
        self.load(url, max_px, true)
    }

    /// Keeps only these (url, max px) viewer images, decoded or loading; returns the dropped
    /// ones for the caller to free their GPU textures. An empty `keep` (viewer closed) frees all.
    pub fn keep_viewer(&self, keep: &[(&str, u32)]) -> Vec<Arc<RenderImage>> {
        let keep: Vec<String> = keep.iter().map(|(url, max)| format!("{url}#max{max}")).collect();
        self.viewer.lock().unwrap().retain(&keep)
    }

    /// Images evicted from the cache: the UI thread hands them to `App::drop_image` to free their GPU textures.
    pub fn take_released(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut *self.released.lock().unwrap())
    }

    /// Like [`Self::resolve`] for images shown small (cards): one larger than `max_px` on a
    /// side is downscaled after download. Card images can be huge: Opsgenie's 32 px alert
    /// icon is 10000×10000, 400 MB once decoded.
    pub fn resolve_max(self: &Arc<Self>, url: &str, max_px: u32) -> ImageSource {
        self.load(url, max_px, false)
    }

    fn load(self: &Arc<Self>, url: &str, max_px: u32, viewer: bool) -> ImageSource {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return ImageSource::from(url.to_string());
        }
        let key = format!("{url}#max{max_px}");
        let images = if viewer { &self.viewer } else { &self.images };
        let (img, download) = images.lock().unwrap().get(&key, std::time::Instant::now());
        if let Some(img) = img {
            return ImageSource::Render(img);
        }
        if download {
            let (this, url) = (self.clone(), url.to_string());
            self.rt.spawn(async move {
                let bytes = if ams::is_ams_url(&url) {
                    ams::fetch(&this.session, &url).await
                } else {
                    ams::fetch_public(&url, MAX_IMAGE_BYTES).await
                };
                let gate = this.clone();
                let decoded = match bytes {
                    Ok(b) => Ok(tokio::task::spawn_blocking(move || {
                        let _one_at_a_time = viewer.then(|| gate.viewer_decode.lock().unwrap());
                        decode(&b, max_px)
                    })
                    .await
                    .ok()
                    .flatten()),
                    Err(e) => Err(e),
                };
                let mut images = if viewer { this.viewer.lock().unwrap() } else { this.images.lock().unwrap() };
                match decoded {
                    Ok(Some(img)) => {
                        let size = decoded_size(&img);
                        let dropped = images.ready(&key, img, size);
                        this.released.lock().unwrap().extend(dropped);
                        let _ = this.ready.send(());
                    }
                    // Not an image format we can show (or too big once decoded): don't download it again.
                    Ok(None) => images.missing(&key),
                    Err(e) => {
                        log::warn!("image download failed: {e}");
                        images.failed(&key, std::time::Instant::now());
                    }
                }
            });
        }
        ImageSource::Image(self.placeholder.clone())
    }
}

/// Longest side of a message image as handed to gpui: inline images are drawn at most
/// `IMAGE_BOX` points (px, not zoomed), so twice that is sharp on Retina.
pub const SHOWN_MAX_PX: u32 = teams_core::richtext::IMAGE_BOX.0 * 2;

/// `image` downscaled to fit `max` px (see [`downscale`]); one that fits or can't be decoded stays as it is.
pub fn thumbnail(image: Arc<Image>, max: u32) -> Arc<Image> {
    match downscale(image.bytes().to_vec(), max) {
        b if b.is_empty() || b == image.bytes() => image,
        b => Arc::new(Image::from_bytes(ImageFormat::Png, b)),
    }
}

/// Decodes `bytes` for drawing, at most `max` px on a side (EXIF orientation applied, BGRA
/// like gpui's own loader). Animated GIFs at [`SHOWN_MAX_PX`] or more stay animated at full
/// size (MAX_DECODED_PIXELS bounds them); smaller caps keep the first frame.
/// `None`: not an image we can show, or over the decode budget.
fn decode(bytes: &[u8], max: u32) -> Option<Arc<RenderImage>> {
    use image::AnimationDecoder as _;
    let format = decodable(bytes)?;
    let size = imagesize::blob_size(bytes).ok()?;
    let fits = size.width <= max as usize && size.height <= max as usize;
    if format == ImageFormat::Gif && (fits || max >= SHOWN_MAX_PX) {
        let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let mut frames = Vec::new();
        for mut frame in decoder.into_frames().flatten() {
            frame.buffer_mut().chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            frames.push(frame);
        }
        return (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)));
    }
    let mut img = decode_oriented(bytes)?;
    if !fits {
        img = img.thumbnail(max, max);
    }
    let mut data = img.into_rgba8();
    data.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(data)])))
}

/// The first frame of `bytes`, turned upright per its EXIF orientation (photos).
fn decode_oriented(bytes: &[u8]) -> Option<image::DynamicImage> {
    use image::ImageDecoder as _;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}

/// Bytes of decoded pixels held by `img` (all frames).
fn decoded_size(img: &RenderImage) -> usize {
    (0..img.frame_count()).filter_map(|i| img.as_bytes(i)).map(<[u8]>::len).sum()
}

/// An image larger than `max` px on a side, as a PNG that fits; others unchanged. One we
/// can't decode becomes empty (not shown): passing it on would let gpui decode it unbounded.
/// A downscaled GIF keeps only its first frame.
fn downscale(bytes: Vec<u8>, max: u32) -> Vec<u8> {
    let fits = imagesize::blob_size(&bytes).is_ok_and(|s| s.width <= max as usize && s.height <= max as usize);
    if fits {
        return bytes;
    }
    if !within_decode_budget(&bytes) {
        return Vec::new();
    }
    let Some(img) = decode_oriented(&bytes) else { return Vec::new() };
    let mut out = std::io::Cursor::new(Vec::new());
    match img.thumbnail(max, max).write_to(&mut out, image::ImageFormat::Png) {
        Ok(()) => out.into_inner(),
        Err(_) => Vec::new(),
    }
}

/// Decoded pixels (all frames) we let gpui allocate for one image: ~200 MB of RGBA,
/// room for a 48 MP photo. gpui decodes GIFs with no limits and keeps every frame
/// at full canvas size, so a few hundred bytes could otherwise ask for gigabytes.
const MAX_DECODED_PIXELS: u64 = 50_000_000;

/// The format of `bytes` if it's an image we can show without blowing the decode budget.
fn decodable(bytes: &[u8]) -> Option<ImageFormat> {
    sniff_format(bytes).filter(|_| within_decode_budget(bytes))
}

fn within_decode_budget(bytes: &[u8]) -> bool {
    let Ok(size) = imagesize::blob_size(bytes) else { return false };
    let canvas = size.width as u64 * size.height as u64;
    let pixels = if bytes.starts_with(b"GIF") { gif_frame_pixels(bytes, canvas) } else { canvas };
    pixels <= MAX_DECODED_PIXELS
}

/// Sum over a GIF's frames of the pixels the decoder allocates for each (at least the
/// canvas), by walking the block structure without decoding anything.
fn gif_frame_pixels(b: &[u8], canvas: u64) -> u64 {
    let table = |packed: u8| if packed & 0x80 != 0 { 3 << ((packed & 7) + 1) } else { 0 };
    let skip_sub_blocks = |mut i: usize| {
        while let Some(&len) = b.get(i) {
            i += 1 + len as usize;
            if len == 0 {
                break;
            }
        }
        i
    };
    let Some(&packed) = b.get(10) else { return u64::MAX };
    let (mut i, mut total) = (13 + table(packed), 0u64);
    while let Some(&block) = b.get(i) {
        match block {
            0x21 => i = skip_sub_blocks(i + 2),
            0x2c => {
                let Some(d) = b.get(i + 1..i + 10) else { break };
                let frame = u16::from_le_bytes([d[4], d[5]]) as u64 * u16::from_le_bytes([d[6], d[7]]) as u64;
                total = total.saturating_add(frame.max(canvas));
                i = skip_sub_blocks(i + 11 + table(d[8]));
            }
            _ => break,
        }
    }
    total
}

/// `name` with control and bidi-override characters removed (they can disguise the real
/// extension) and an extension matching the image's actual `format`.
fn image_file_name(name: &str, format: ImageFormat) -> String {
    let exts: &[&str] = match format {
        ImageFormat::Png => &["png"],
        ImageFormat::Jpeg => &["jpg", "jpeg"],
        ImageFormat::Gif => &["gif"],
        ImageFormat::Webp => &["webp"],
        ImageFormat::Bmp => &["bmp"],
        _ => &["img"],
    };
    let name: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect();
    match name.rsplit_once('.') {
        Some((_, ext)) if exts.contains(&ext.to_ascii_lowercase().as_str()) => name,
        Some((stem, _)) => format!("{stem}.{}", exts[0]),
        None => format!("{name}.{}", exts[0]),
    }
}

/// Writes a downloaded file with `com.apple.quarantine` set, as browsers do, so Gatekeeper
/// still vets it when opened (we're not sandboxed, so macOS doesn't add it for us).
/// Never replaces an existing file: `AlreadyExists` if `path` is taken.
fn write_quarantined(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(bytes)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let value = format!("0081;{secs:08x};Parley;");
        let set = unsafe {
            libc::setxattr(c_path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0)
        };
        if set != 0 {
            let err = std::io::Error::last_os_error();
            let _ = std::fs::remove_file(path);
            return Err(err);
        }
    }
    Ok(())
}

/// Saves `bytes` in `dir` as `name`, or `name (1)`… for the first one free. `create_new`
/// claims the name, so two saves at once (or another app) can't overwrite each other.
fn save_numbered(dir: &std::path::Path, name: &str, bytes: &[u8]) -> Result<std::path::PathBuf> {
    for n in 0.. {
        let path = dir.join(numbered_name(name, n));
        match write_quarantined(&path, bytes) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    unreachable!("unbounded range")
}

/// `name` for n = 0, then `stem (n).ext` like Finder and browsers. Path separators in a
/// sender-chosen name are replaced so the file stays in the target folder.
fn numbered_name(name: &str, n: u32) -> String {
    let name = name.replace(['/', '\\'], "_");
    let name = if name.is_empty() || name.starts_with('.') { format!("image{name}") } else { name };
    if n == 0 {
        return name;
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
        None => format!("{name} ({n})"),
    }
}

fn sniff_format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, 0xff, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', ..] => Some(ImageFormat::Gif),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(ImageFormat::Webp),
        [b'B', b'M', ..] => Some(ImageFormat::Bmp),
        _ => None,
    }
}

/// Pictures of people, group chats and teams: memory + disk cache (refreshed
/// daily), downloaded on demand. Keyed by MRI, conversation id or `team:{group}`.
pub struct AvatarCache {
    session: Arc<Session>,
    rt: tokio::runtime::Handle,
    ready: mpsc::UnboundedSender<()>,
    me: String,
    images: Mutex<Images<Arc<Image>>>,
    downloads: Arc<tokio::sync::Semaphore>,
    dir: Option<std::path::PathBuf>,
}

const AVATAR_SIZE: &str = "HR96x96";
const AVATAR_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

impl AvatarCache {
    fn new(session: Arc<Session>, rt: tokio::runtime::Handle, ready: mpsc::UnboundedSender<()>, me: String) -> Self {
        let dir = dirs::cache_dir().map(|d| d.join(teams_core::APP_DIR).join("avatars"));
        if let Some(d) = &dir {
            let _ = std::fs::create_dir_all(d);
        }
        let downloads = Arc::new(tokio::sync::Semaphore::new(AVATAR_DOWNLOADS));
        Self { session, rt, ready, me, images: Mutex::new(Images::new(AVATARS_BUDGET)), downloads, dir }
    }

    fn path(&self, mri: &str) -> Option<std::path::PathBuf> {
        let safe: String = mri.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        Some(self.dir.as_ref()?.join(format!("{safe}.jpg")))
    }

    fn get(self: &Arc<Self>, mri: &str, which: teams_core::mt::Picture) -> Option<Arc<Image>> {
        let mut images = self.images.lock().unwrap();
        let (img, load) = images.get(mri, std::time::Instant::now());
        if !load {
            return img;
        }
        // Disk first; an empty file records "no picture".
        let path = self.path(mri);
        let cached = path.as_ref().and_then(|p| Some((std::fs::metadata(p).ok()?, std::fs::read(p).ok()?)));
        let fresh = cached.as_ref().is_some_and(|(meta, _)| meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age < AVATAR_MAX_AGE));
        match &cached {
            Some((_, bytes)) if bytes.is_empty() && fresh => images.missing(mri),
            Some((_, bytes)) => {
                if let Some(format) = decodable(bytes) {
                    images.ready(mri, Arc::new(Image::from_bytes(format, bytes.clone())), bytes.len());
                }
            }
            None => {}
        }
        if !fresh {
            let (this, mri) = (self.clone(), mri.to_string());
            self.rt.spawn(async move {
                let Ok(_permit) = this.downloads.acquire().await else { return };
                let result = teams_core::mt::picture(&this.session, &this.me, &which, AVATAR_SIZE).await;
                let mut images = this.images.lock().unwrap();
                match result {
                    Ok(bytes) => {
                        let bytes = bytes.unwrap_or_default();
                        if let Some(p) = this.path(&mri) {
                            let _ = std::fs::write(p, &bytes);
                        }
                        match decodable(&bytes) {
                            Some(format) => {
                                let size = bytes.len();
                                images.ready(&mri, Arc::new(Image::from_bytes(format, bytes)), size);
                                let _ = this.ready.send(());
                            }
                            None => images.missing(&mri),
                        }
                    }
                    Err(e) => {
                        log::debug!("avatar {mri}: {e}");
                        images.failed(&mri, std::time::Instant::now());
                    }
                }
            });
        }
        images.get(mri, std::time::Instant::now()).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_core::csa::ConversationFolders;

    #[test]
    fn huge_card_images_are_downscaled() {
        let png = |w, h| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(w, h).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let small = png(40, 30);
        assert_eq!(downscale(small.clone(), 100), small);
        let size = imagesize::blob_size(&downscale(png(1000, 250), 100)).unwrap();
        assert_eq!((size.width, size.height), (100, 25));
        assert!(downscale(b"not an image".to_vec(), 100).is_empty());
    }

    #[test]
    fn thumbnails_are_small_and_keep_small_or_broken_images() {
        let png = |w, h| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(w, h).write_to(&mut out, image::ImageFormat::Png).unwrap();
            Arc::new(Image::from_bytes(ImageFormat::Png, out.into_inner()))
        };
        let big = thumbnail(png(4032, 3024), 256);
        let size = imagesize::blob_size(big.bytes()).unwrap();
        assert_eq!((size.width, size.height), (256, 192));
        let small = png(100, 50);
        assert!(Arc::ptr_eq(&thumbnail(small.clone(), 256), &small));
        let broken = Arc::new(Image::from_bytes(ImageFormat::Jpeg, vec![0xff, 0xd8, 0xff, 0]));
        assert!(Arc::ptr_eq(&thumbnail(broken.clone(), 256), &broken));
    }

    /// GIF89a with an 8000×8000 logical screen and `frames` 1×1 frames (see audit #2).
    fn bomb_gif(frames: usize) -> Vec<u8> {
        let mut g = b"GIF89a".to_vec();
        g.extend([0x40, 0x1f, 0x40, 0x1f, 0x00, 0, 0]); // 8000×8000, no global table
        for _ in 0..frames {
            g.extend([0x21, 0xf9, 4, 0x04, 0, 0, 0, 0]); // GCE: disposal keep
            g.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0x80, 0, 0, 0, 0xff, 0xff, 0xff]); // 1×1 + 2-colour table
            g.extend([2, 2, 0x44, 0x01, 0]); // LZW data
        }
        g.push(0x3b);
        g
    }

    #[test]
    fn gif_bombs_exceed_decode_budget() {
        assert_eq!(gif_frame_pixels(&bomb_gif(8), 64_000_000), 8 * 64_000_000);
        let size = imagesize::blob_size(&bomb_gif(1)).unwrap();
        assert_eq!((size.width, size.height), (8000, 8000));
        assert!(!within_decode_budget(&bomb_gif(1)));
        assert!(!within_decode_budget(&bomb_gif(8)));
        // A real animated GIF stays within budget.
        let mut gif = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            let frame = || image::Frame::new(image::RgbaImage::new(480, 270));
            enc.encode_frames([frame(), frame(), frame()]).unwrap();
        }
        assert_eq!(gif_frame_pixels(&gif, 480 * 270), 3 * 480 * 270);
        assert!(within_decode_budget(&gif));
        assert!(!within_decode_budget(b"not an image"));
    }

    #[test]
    fn downscale_rejects_bombs() {
        assert!(downscale(bomb_gif(1), 1600).is_empty());
    }

    #[test]
    fn decodable_rejects_bombs_and_keeps_small_images() {
        assert_eq!(decodable(&bomb_gif(1)), None);
        assert_eq!(decodable(PLACEHOLDER_PNG), Some(ImageFormat::Png));
    }

    #[test]
    fn saved_images_get_an_image_extension_and_no_bidi() {
        assert_eq!(image_file_name("photo.png", ImageFormat::Png), "photo.png");
        assert_eq!(image_file_name("photo.JPEG", ImageFormat::Jpeg), "photo.JPEG");
        assert_eq!(image_file_name("photo.zip", ImageFormat::Png), "photo.png");
        assert_eq!(image_file_name("run.terminal", ImageFormat::Gif), "run.gif");
        assert_eq!(image_file_name("README", ImageFormat::Webp), "README.webp");
        assert_eq!(image_file_name("evil\u{202e}gnp.zip", ImageFormat::Png), "evilgnp.png");
        assert_eq!(image_file_name("a\nb.png", ImageFormat::Png), "ab.png");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_images_are_quarantined() {
        use std::os::unix::ffi::OsStrExt;
        let path = std::env::temp_dir().join(format!("parley-quarantine-{}.png", std::process::id()));
        write_quarantined(&path, PLACEHOLDER_PNG).unwrap();
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut buf = [0u8; 128];
        let n = unsafe {
            libc::getxattr(c_path.as_ptr(), c"com.apple.quarantine".as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0)
        };
        let _ = std::fs::remove_file(&path);
        assert!(n > 0, "no quarantine xattr");
        assert!(std::str::from_utf8(&buf[..n as usize]).unwrap().ends_with(";Parley;"));
    }

    /// Quit with a call: Leave is sent, and we go on as soon as the call task is done.
    #[test]
    fn leave_blocking_returns_once_the_call_is_left() {
        let (cmd, mut cmds) = mpsc::unbounded_channel();
        let (done_tx, done) = std::sync::mpsc::channel::<()>();
        let task = std::thread::spawn(move || {
            assert!(matches!(cmds.blocking_recv(), Some(CallCmd::Leave)));
            drop(done_tx);
        });
        let start = std::time::Instant::now();
        CallHandle { cmd, done, video: teams_media::video::VideoFrames::new(|| {}), endpoint_id: String::new(), preview: Default::default(), audio: Default::default() }.leave_blocking();
        assert!(start.elapsed() < LEAVE_TIMEOUT);
        task.join().unwrap();
    }

    /// A call task that never finishes (network down) doesn't hang quit past the bound.
    #[test]
    fn leave_blocking_gives_up_after_the_timeout() {
        let (cmd, _cmds) = mpsc::unbounded_channel();
        let (_done_tx, done) = std::sync::mpsc::channel::<()>();
        let start = std::time::Instant::now();
        CallHandle { cmd, done, video: teams_media::video::VideoFrames::new(|| {}), endpoint_id: String::new(), preview: Default::default(), audio: Default::default() }.leave_blocking();
        let waited = start.elapsed();
        assert!(waited >= LEAVE_TIMEOUT && waited < LEAVE_TIMEOUT + std::time::Duration::from_secs(1));
    }

    fn folders(json: &str) -> ConversationFolders {
        serde_json::from_str(json).unwrap()
    }

    /// A Trouter prepared on the pre-join screen that reconnected since: the call uses the newest
    /// address, and waits while the socket is down.
    #[test]
    fn a_call_takes_the_newest_trouter_connection() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let connected = |s: &str| Event::Connected { surl: s.into() };
        let (tx, mut rx) = mpsc::unbounded_channel();
        for ev in [connected("old"), Event::Disconnected("x".into()), connected("new"), Event::MessageLoss] {
            tx.send(ev).unwrap();
        }
        assert_eq!(rt.block_on(connected_surl(&mut rx)).unwrap(), "new");
        tx.send(connected("a")).unwrap();
        tx.send(Event::Disconnected("x".into())).unwrap();
        let waiting = rt.block_on(async { tokio::time::timeout(std::time::Duration::from_millis(50), connected_surl(&mut rx)).await });
        assert!(waiting.is_err(), "down: still waiting");
        tx.send(connected("b")).unwrap();
        assert_eq!(rt.block_on(connected_surl(&mut rx)).unwrap(), "b");
        drop(tx);
        assert!(rt.block_on(connected_surl(&mut rx)).is_err());
    }

    /// Reactions and edits arrive as `MessageUpdate` (checked live): not new messages.
    #[test]
    fn only_new_message_pushes_count_as_new() {
        let store = Mutex::new(Store::open_in_memory().unwrap());
        let push = |kind: &str| trouter::Push {
            path: "/messaging".into(),
            body: serde_json::json!({"resourceType": kind, "resourceLink": "https://x/v1/users/ME/conversations/19:c@thread.v2/messages/5",
                "resource": {"id": "5", "messagetype": "RichText/Html", "content": "old text", "properties": {"emotions": []}}}),
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (kind, expect) in [("NewMessage", true), ("MessageUpdate", false)] {
            match rt.block_on(handle_push(&store, push(kind))) {
                Some(UiEvent::Message { conv, new, .. }) => assert_eq!((conv.as_str(), new), ("19:c@thread.v2", expect)),
                _ => panic!("{kind}: no message event"),
            }
        }
    }

    #[test]
    fn activity_read_state_is_cached() {
        let mut store = Store::open_in_memory().unwrap();
        let feed = teams_core::activity::FEED;
        let item = Message { id: "5".into(), properties: serde_json::json!({"isread": "false"}), ..Default::default() };
        store.upsert_messages(feed, &[item]).unwrap();
        mark_cached_read(&mut store, "5");
        assert_eq!(store.messages(feed, 10).unwrap()[0].properties["isread"], "true");
        // The bookmark survives restarts and never moves back.
        assert_eq!(read_before(&store), 0);
        save_read_before(&store, 200);
        save_read_before(&store, 100);
        assert_eq!(read_before(&store), 200);
    }

    #[test]
    fn image_cache_retries_failures_and_drops_least_used() {
        let img = || Arc::new(Image::from_bytes(ImageFormat::Png, PLACEHOLDER_PNG.to_vec()));
        let t0 = std::time::Instant::now();
        let mut images = Images::new(100);
        assert!(images.get("a", t0).1, "starts a download");
        assert!(!images.get("a", t0).1, "already loading");
        images.failed("a", t0);
        assert!(!images.get("a", t0 + std::time::Duration::from_secs(5)).1);
        assert!(images.get("a", t0 + RETRY_FAILED_AFTER).1, "retried after a while");
        images.ready("a", img(), 60);
        images.get("b", t0);
        images.ready("b", img(), 30);
        assert!(images.get("a", t0).0.is_some()); // "a" used more recently than "b"
        images.get("c", t0);
        let dropped = images.ready("c", img(), 30);
        assert_eq!(dropped.len(), 1, "the evicted image is handed back to free its texture");
        assert_eq!(images.bytes, 90);
        assert!(images.get("b", t0).0.is_none(), "least recently used dropped");
        assert!(images.get("a", t0).0.is_some() && images.get("c", t0).0.is_some());
        // An image forgotten while it loaded isn't stored.
        assert_eq!(images.ready("never-asked", img(), 5).len(), 1);
        assert_eq!(images.bytes, 90);
    }

    #[test]
    fn on_screen_images_are_not_evicted() {
        let img = || Arc::new(Image::from_bytes(ImageFormat::Png, PLACEHOLDER_PNG.to_vec()));
        let now = std::time::Instant::now();
        let mut images = Images::new(100).with_on_screen(ON_SCREEN);
        for k in ["a", "b"] {
            images.get(k, now);
            images.ready(k, img(), 60);
            images.get(k, now); // drawn
        }
        assert_eq!(images.bytes, 120, "both on screen: over budget rather than evicting one");
    }

    /// The viewer's ring: only what it still shows (or will step to) stays, loaded or loading.
    #[test]
    fn viewer_ring_keeps_only_what_it_is_told() {
        let img = || Arc::new(Image::from_bytes(ImageFormat::Png, PLACEHOLDER_PNG.to_vec()));
        let now = std::time::Instant::now();
        let mut images = Images::new(usize::MAX);
        for k in ["1#max512", "2#max512", "3#max512", "4#max512"] {
            images.get(k, now);
        }
        for k in ["1#max512", "2#max512", "3#max512"] {
            images.ready(k, img(), 10);
        }
        let dropped = images.retain(&["2#max512".into(), "3#max512".into(), "4#max512".into()]);
        assert_eq!((dropped.len(), images.bytes), (1, 20));
        assert_eq!(images.retain(&[]).len(), 2, "closing frees everything loaded");
        assert_eq!(images.bytes, 0);
        assert_eq!(images.ready("4#max512", img(), 10).len(), 1, "a step-ahead still loading at close is dropped on arrival");
    }

    #[test]
    fn decode_caps_size_and_keeps_gif_animation() {
        let png = |w, h| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(w, h).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let big = decode(&png(4032, 3024), 1024).unwrap();
        assert_eq!((big.size(0).width.0, big.size(0).height.0), (1024, 768));
        assert_eq!(decoded_size(&big), 1024 * 768 * 4);
        let small = decode(&png(40, 30), 1024).unwrap();
        assert_eq!(small.size(0).width.0, 40, "never upscaled");
        assert!(decode(b"not an image", 1024).is_none());
        assert!(decode(&bomb_gif(1), 1024).is_none());
        let mut gif = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            let frame = || image::Frame::new(image::RgbaImage::new(48, 27));
            enc.encode_frames([frame(), frame(), frame()]).unwrap();
        }
        assert_eq!(decode(&gif, SHOWN_MAX_PX).unwrap().frame_count(), 3);
    }

    /// Official Teams added X to Favorites meanwhile; our drag used the old items.
    #[test]
    fn retry_rebases_on_fresh_folders() {
        let fresh = folders(
            r#"{"folderHierarchyVersion":6,"conversationFolders":[
                {"id":"fav","name":"Favorites","folderType":"Favorites","isExpanded":true,"conversationFolderItems":[
                    {"conversationId":"a"},{"conversationId":"b"},{"conversationId":"x"}]},
                {"id":"ops","name":"Ops","folderType":"UserCreated","conversationFolderItems":[{"conversationId":"c"}]},
                {"id":"rc","name":"Chats","folderType":"RecentChats","conversationFolderItems":[{"conversationId":"c"}]}]}"#,
        );
        let reorder = |order: &[&str]| FolderOp::Reorder { folder: "fav".into(), order: order.iter().map(|s| s.to_string()).collect() };
        assert_eq!(reorder(&["b", "a"]).rebase(&fresh), Some(reorder(&["b", "a", "x"])));
        assert_eq!(reorder(&["a", "b"]).rebase(&fresh), None);
        // The chat moved to Ops elsewhere: move it from there, not from where we last saw it.
        let mv = FolderOp::Move { conv: "c".into(), from: None, to: Some("fav".into()) };
        assert_eq!(mv.rebase(&fresh), Some(FolderOp::Move { conv: "c".into(), from: Some("ops".into()), to: Some("fav".into()) }));
        assert_eq!(FolderOp::Move { conv: "c".into(), from: None, to: Some("ops".into()) }.rebase(&fresh), None);
        // Already applied by the first attempt.
        assert_eq!(FolderOp::Add("Ops".into()).rebase(&fresh), None);
        assert_eq!(FolderOp::Expand { folder: "fav".into(), expanded: true }.rebase(&fresh), None);
        assert_eq!(FolderOp::Delete("gone".into()).rebase(&fresh), None);
    }

    #[test]
    fn downloads_never_overwrite() {
        assert_eq!(numbered_name("Screenshot 1.png", 0), "Screenshot 1.png");
        assert_eq!(numbered_name("Screenshot 1.png", 1), "Screenshot 1 (1).png");
        assert_eq!(numbered_name("archive.tar.gz", 2), "archive.tar (2).gz");
        assert_eq!(numbered_name("README", 3), "README (3)");
        assert_eq!(numbered_name("../../etc/x.png", 0), "image.._.._etc_x.png");
        assert_eq!(numbered_name("", 0), "image");
    }

    /// A taken name is never overwritten: the next save goes to `name (1)`.
    #[test]
    fn saves_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("parley-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = save_numbered(&dir, "a.png", b"one").unwrap();
        let second = save_numbered(&dir, "a.png", b"two").unwrap();
        let (one, two) = (std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((first.file_name().unwrap(), second.file_name().unwrap()), ("a.png".as_ref(), "a (1).png".as_ref()));
        assert_eq!((one.as_slice(), two.as_slice()), (&b"one"[..], &b"two"[..]));
    }
}
