//! Bridge between the gpui UI and the async Teams client.
//!
//! Network and cache work runs on a tokio runtime (reqwest needs it); the UI
//! awaits the returned `JoinHandle`s from gpui tasks, which works across executors.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use gpui::{Image, ImageFormat, ImageSource};
use teams_core::chat::{self, Message};
use teams_core::csa::Sidebar;
use teams_core::trouter::{self, Event};
use teams_core::{Session, ams};
use teams_store::{Store, sync};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

pub type Result<T> = std::result::Result<T, String>;

/// Messages shown when a conversation is opened; older ones load on scroll.
pub const VISIBLE_MESSAGES: u32 = 200;

pub struct Backend {
    rt: Runtime,
    session: Arc<Session>,
    store: Arc<Mutex<Store>>,
    /// Our user's object id (without the `8:orgid:` prefix).
    pub me: String,
    images: Arc<ImageCache>,
}

/// A message being composed.
#[derive(Default)]
pub struct Draft {
    pub text: String,
    /// People picked with `@`: (mri, display name). Their `@Name` in `text` becomes a mention.
    pub mentions: Vec<(String, String)>,
    pub images: Vec<PastedImage>,
    /// Channel post to reply to.
    pub reply_to: Option<String>,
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
}

/// Real-time changes for the UI, after the cache has been updated.
pub enum UiEvent {
    /// A message was added, edited or deleted (already stored).
    Message { conv: String, message: Message },
    /// Someone is typing (`None` = stopped).
    Typing { conv: String, who: Option<String> },
    /// Pushes may have been missed or a chat appeared/changed: resync over REST.
    Resync,
    Online(bool),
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
        let me = rt.block_on(session.account()).oid;
        let store = Store::open(&teams_store::default_path()).map_err(|e| e.to_string())?;
        let session = Arc::new(session);
        let images = Arc::new(ImageCache::new(session.clone(), rt.handle().clone(), image_ready));
        Ok(Arc::new(Self { rt, session, store: Arc::new(Mutex::new(store)), me, images }))
    }

    fn spawn<F, T>(&self, f: F) -> JoinHandle<T>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        self.rt.spawn(f)
    }

    /// Sends a draft, then syncs the conversation so the new message is cached.
    pub fn send(&self, conv: String, draft: Draft) -> JoinHandle<Result<()>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let mut out = chat::Outgoing { reply_to: draft.reply_to.clone(), ..Default::default() };
            let mut html = teams_core::richtext::compose_html(&draft.text);
            // Picked people whose `@Name` is still in the text become mentions; item ids
            // are numbered by what's actually present so they stay contiguous.
            for (mri, name) in &draft.mentions {
                let needle = format!("@{}", escape_html(name));
                if html.contains(&needle) {
                    html = html.replacen(&needle, &chat::mention_html(out.mentions.len(), name), 1);
                    out.mentions.push(chat::Mention { mri: mri.clone(), display_name: name.clone() });
                }
            }
            for img in draft.images {
                let (w, h) = display_size(img.width, img.height);
                let up = ams::upload_image(&session, &conv, img.bytes, "image.png").await.map_err(|e| e.to_string())?;
                html.push_str(&ams::image_html(&up, w, h));
                out.ams_refs.push(up.id);
            }
            out.html = html;
            chat::send(&session, &conv, &out).await.map_err(|e| e.to_string())?;
            sync::sync_messages(&session, &store, &conv).await.map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    /// Edits, deletes or reacts to a message, then re-fetches it into the cache.
    pub fn act(&self, message: Message, action: Action) -> JoinHandle<Result<()>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let conv = message.conversation_id.clone();
            let res = match action {
                Action::Edit(text) => {
                    let out = chat::Outgoing { html: teams_core::richtext::compose_html(&text), ..Default::default() };
                    chat::edit(&session, &message, &out).await
                }
                Action::Delete => chat::delete(&session, &conv, &message.id).await,
                Action::React { key, add } => chat::set_reaction(&session, &conv, &message.id, &key, add).await,
            };
            res.map_err(|e| e.to_string())?;
            let fresh = chat::get_message(&session, &conv, &message.id).await.map_err(|e| e.to_string())?;
            store.lock().unwrap().upsert_messages(&conv, &[fresh]).map_err(|e| e.to_string())
        })
    }

    /// Fire-and-forget "is typing" notification.
    pub fn typing(&self, conv: String) {
        let session = self.session.clone();
        self.spawn(async move {
            if let Err(e) = chat::send_typing(&session, &conv).await {
                log::debug!("typing: {e}");
            }
        });
    }

    /// Fire-and-forget read receipt up to `message`.
    pub fn mark_read(&self, message: Message) {
        let session = self.session.clone();
        self.spawn(async move {
            if let Err(e) = chat::mark_read(&session, &message.conversation_id, &message).await {
                log::warn!("mark read: {e}");
            }
        });
    }

    /// Starts the Trouter push channel; events arrive after the cache is updated.
    pub fn start_realtime(&self) -> mpsc::UnboundedReceiver<UiEvent> {
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (tr_tx, mut tr_rx) = mpsc::unbounded_channel();
        self.spawn(trouter::run(self.session.clone(), tr_tx));
        let store = self.store.clone();
        self.spawn(async move {
            while let Some(event) = tr_rx.recv().await {
                let ui = match event {
                    Event::Connected => {
                        let _ = ui_tx.send(UiEvent::Online(true));
                        UiEvent::Resync
                    }
                    Event::MessageLoss => UiEvent::Resync,
                    Event::Disconnected(_) => UiEvent::Online(false),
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

    pub fn images(&self) -> Arc<ImageCache> {
        self.images.clone()
    }

    /// Instant, from the local cache.
    pub fn cached_sidebar(&self) -> Option<SidebarData> {
        let store = self.store.lock().unwrap();
        let sidebar = store.sidebar().ok()??;
        Some(with_names(&store, sidebar))
    }

    pub fn sync_sidebar(&self) -> JoinHandle<Result<SidebarData>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            let sidebar = sync::sync_sidebar(&session, &store).await.map_err(|e| e.to_string())?;
            Ok(with_names(&store.lock().unwrap(), sidebar))
        })
    }

    /// Instant, from the local cache. Oldest first.
    pub fn cached_messages(&self, conv: &str) -> Vec<Message> {
        self.store.lock().unwrap().messages(conv, VISIBLE_MESSAGES).unwrap_or_default()
    }

    /// Instant, from the local cache: the newest `limit` messages, oldest first.
    pub fn cached_window(&self, conv: &str, limit: u32) -> Vec<Message> {
        self.store.lock().unwrap().messages(conv, limit).unwrap_or_default()
    }

    /// Fetches new messages, then returns the updated window (oldest first).
    pub fn sync_messages(&self, conv: String, limit: u32) -> JoinHandle<Result<Vec<Message>>> {
        let (session, store) = (self.session.clone(), self.store.clone());
        self.spawn(async move {
            sync::sync_messages(&session, &store, &conv).await.map_err(|e| e.to_string())?;
            store.lock().unwrap().messages(&conv, limit).map_err(|e| e.to_string())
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

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Inline images are shown at most 250 px tall (like Teams), keeping the aspect ratio.
fn display_size(w: u32, h: u32) -> (u32, u32) {
    const MAX_H: u32 = 250;
    if h <= MAX_H || h == 0 { (w, h) } else { (w * MAX_H / h, MAX_H) }
}

async fn handle_push(store: &Mutex<Store>, push: trouter::Push) -> Option<UiEvent> {
    match push.resource_type.as_str() {
        "NewMessage" | "MessageUpdate" => {
            let conv = push.conversation_id()?;
            let mut message: Message = serde_json::from_value(push.resource).ok()?;
            message.conversation_id = conv.clone();
            match message.message_type.as_str() {
                "Control/Typing" => Some(UiEvent::Typing { conv, who: message.display_name.or(Some(String::new())) }),
                "Control/ClearTyping" => Some(UiEvent::Typing { conv, who: None }),
                t if t.starts_with("Control/") => None,
                _ => {
                    if let Err(e) = store.lock().unwrap().upsert_messages(&conv, std::slice::from_ref(&message)) {
                        log::warn!("store push: {e}");
                    }
                    Some(UiEvent::Message { conv, message })
                }
            }
        }
        // New chats, renames, membership changes: the sidebar needs a refresh.
        "ConversationUpdate" | "ThreadUpdate" => Some(UiEvent::Resync),
        _ => None,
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
    /// `None` = download in flight or failed.
    images: Mutex<HashMap<String, Option<Arc<Image>>>>,
    placeholder: Arc<Image>,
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
            images: Mutex::default(),
            placeholder: Arc::new(Image::from_bytes(ImageFormat::Png, PLACEHOLDER_PNG.to_vec())),
        }
    }

    /// Image source for a URL in message HTML. Remote images download in the
    /// background; the view is re-rendered once they arrive.
    pub fn resolve(self: &Arc<Self>, url: &str) -> ImageSource {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return ImageSource::from(url.to_string());
        }
        let mut images = self.images.lock().unwrap();
        match images.get(url) {
            Some(Some(img)) => return ImageSource::Image(img.clone()),
            Some(None) => {}
            None => {
                images.insert(url.to_string(), None);
                let (this, url) = (self.clone(), url.to_string());
                self.rt.spawn(async move {
                    let bytes = if ams::is_ams_url(&url) {
                        ams::fetch(&this.session, &url).await
                    } else {
                        ams::fetch_public(this.session.http(), &url, MAX_IMAGE_BYTES).await
                    };
                    match bytes {
                        Ok(bytes) => {
                            if let Some(format) = sniff_format(&bytes) {
                                let img = Arc::new(Image::from_bytes(format, bytes));
                                this.images.lock().unwrap().insert(url, Some(img));
                                let _ = this.ready.send(());
                            }
                        }
                        Err(e) => log::warn!("image download failed: {e}"),
                    }
                });
            }
        }
        ImageSource::Image(self.placeholder.clone())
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
