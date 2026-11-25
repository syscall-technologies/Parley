//! Message composer: Enter sends, Shift+Enter breaks the line, markdown subset,
//! `@` mentions (people, and the team, channels, tags or Everyone), pasted images, emoji,
//! GIF and sticker pickers, edit mode (Up in an empty composer edits our last message),
//! attached files (paperclip, ⌥⌘O, or dropped), typing notifications.

use crate::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, ClipboardEntry, ClipboardItem, Context, Entity, EventEmitter, FontWeight, Image, ImageFormat, PathPromptOptions,
    SharedString, Subscription, Window, actions, div, img, prelude::*, px, rems,
};
use gpui_component::attachment::{Attachment, AttachmentContent, AttachmentDescription, AttachmentMedia, AttachmentStatus, AttachmentTitle};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{InlineToken, InputContent, InputEvent, MoveUp, Position, Textarea, TextareaState};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme, Icon, Sizable};
use gpui_kit_assets::IconName as Lucide;
use teams_core::chat::{Mention, Message, Quote};
use teams_core::csa::Sidebar;
use teams_core::richtext;

use crate::backend::{Action, Backend, Draft, PastedImage};
use crate::emoji_picker::{EmojiPicker, Picked};
use crate::gif_picker::{self, GifPicker};
use crate::theme;

/// Teams sends "is typing" at most this often while you type.
const TYPING_EVERY: Duration = Duration::from_secs(4);
const MAX_MENTION_SUGGESTIONS: usize = 6;

actions!(composer, [AttachFiles]);

/// Emitted after a message was sent or edited, so the conversation reloads from the cache.
pub struct Sent;

/// Up in the empty composer: edit our last message (in the thread being replied to, if any).
pub struct EditLast(pub Option<String>);

pub struct Composer {
    backend: Arc<Backend>,
    conv: String,
    /// People that can be @mentioned: (mri, display name).
    members: Vec<(String, String)>,
    /// The team, its channels and tags (channels), or Everyone (group chats): offered first.
    groups: Vec<Mention>,
    input: Entity<TextareaState>,
    mentions: Vec<Mention>,
    /// Teams message links in the text, shown as their "Sender: preview" text (atomic tokens
    /// whose text is the URL): (text, URL).
    links: Vec<(String, String)>,
    /// Current `@query` being typed, if any.
    mention_query: Option<String>,
    images: Vec<(PastedImage, Arc<Image>)>,
    files: Vec<FileChip>,
    next_file: u64,
    /// Send was pressed while files were still uploading: it goes when they're done.
    send_when_uploaded: bool,
    editing: Option<Message>,
    reply_to: Option<(String, SharedString)>,
    quote: Option<Quote>,
    last_typing: Option<Instant>,
    sending: bool,
    error: Option<SharedString>,
    /// Open emoji picker; a pick goes in at the cursor.
    emoji_picker: Option<Entity<EmojiPicker>>,
    gif_picker: Option<Entity<GifPicker>>,
    _subscription: Subscription,
}

impl EventEmitter<Sent> for Composer {}
impl EventEmitter<EditLast> for Composer {}

/// `text` with each message link's URL (first unclaimed occurrence) as a token showing its text.
fn with_links(text: &str, links: &[(String, String)]) -> InputContent {
    let mut spans: Vec<(std::ops::Range<usize>, InlineToken)> = Vec::new();
    for (i, (label, url)) in links.iter().enumerate() {
        let mut from = 0;
        while let Some(at) = text[from..].find(url.as_str()).map(|p| p + from) {
            let range = at..at + url.len();
            if !spans.iter().any(|(r, _)| r.start < range.end && range.start < r.end) {
                spans.push((range, InlineToken::new(format!("msglink-{i}"), url.clone()).with_label(label.clone())));
                break;
            }
            from = range.end;
        }
    }
    spans.sort_by_key(|(r, _)| r.start);
    spans.into_iter().fold(InputContent::new(text.to_string()), |content, (range, token)| {
        let fallback = content.clone();
        content.with_token(range, token).unwrap_or(fallback)
    })
}

/// A message link in the composer: its "Sender: preview" text, coloured and underlined like a
/// link in a message; atomic (Backspace removes it whole).
fn link_token(token: &gpui_component::input::InlineTokenContext, _: &mut Window, cx: &mut gpui::App) -> gpui::AnyElement {
    let theme = cx.theme();
    div()
        .h(token.line_height())
        .max_w(token.available_width())
        .flex()
        .items_center()
        .text_color(theme.link)
        .underline()
        .when(token.is_selected(), |d| d.bg(theme.selection))
        .child(div().min_w_0().text_ellipsis().child(token.token().label().clone()))
        .into_any_element()
}

/// What was in the composer when Send was pressed.
struct Kept {
    text: String,
    mentions: Vec<Mention>,
    links: Vec<(String, String)>,
    images: Vec<(PastedImage, Arc<Image>)>,
    files: Vec<FileChip>,
    editing: Option<Message>,
    reply_to: Option<(String, SharedString)>,
    quote: Option<Quote>,
}

/// A file attached in the composer: it uploads right away (like Teams), Send waits for it.
#[derive(Clone)]
struct FileChip {
    key: u64,
    name: SharedString,
    size: u64,
    upload: Upload,
}

#[derive(Clone, Debug, PartialEq)]
enum Upload {
    Uploading,
    /// The message's `properties.files` entry.
    Done(serde_json::Value),
    Failed(SharedString),
}

impl Upload {
    /// An upload's result; only an upload in progress takes one.
    fn finish(&mut self, result: Result<serde_json::Value, String>) {
        if *self == Upload::Uploading {
            *self = match result {
                Ok(entry) => Upload::Done(entry),
                Err(e) => Upload::Failed(e.into()),
            };
        }
    }
}

/// Whether a draft with these files can be sent.
#[derive(Debug, PartialEq)]
enum Ready {
    Now,
    Wait,
    Failed,
}

fn ready(files: &[FileChip]) -> Ready {
    if files.iter().any(|f| matches!(f.upload, Upload::Failed(_))) {
        Ready::Failed
    } else if files.iter().any(|f| f.upload == Upload::Uploading) {
        Ready::Wait
    } else {
        Ready::Now
    }
}

impl Composer {
    pub fn new(
        backend: Arc<Backend>,
        conv: String,
        members: Vec<(String, String)>,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(placeholder.to_string()).submit_on_enter(true).auto_grow(1, 10)
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
            InputEvent::Change => this.on_change(cx),
            _ => {}
        });
        let mut this = Self {
            backend,
            conv,
            members,
            groups: Vec::new(),
            input,
            mentions: Vec::new(),
            links: Vec::new(),
            mention_query: None,
            images: Vec::new(),
            files: Vec::new(),
            next_file: 0,
            send_when_uploaded: false,
            editing: None,
            reply_to: None,
            quote: None,
            last_typing: None,
            sending: false,
            error: None,
            emoji_picker: None,
            gif_picker: None,
            _subscription: subscription,
        };
        // Dev aid for screenshots: start with this text (e.g. `@` for the mention list).
        if let Ok(text) = std::env::var("PARLEY_DEBUG_COMPOSE") {
            this.input.update(cx, |input, cx| input.set_value(text, window, cx));
            this.on_change(cx);
        }
        this
    }

    /// Group mentions; for a channel (`team`: its team id) the team's tags are fetched and added.
    pub fn set_groups(&mut self, groups: Vec<Mention>, team: Option<String>, cx: &mut Context<Self>) {
        self.groups = groups;
        let Some(team) = team else { return };
        let task = self.backend.tags(team);
        cx.spawn(async move |this, cx| {
            match task.await.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(tags) => _ = this.update(cx, |this, _| {
                    this.groups.extend(tags.into_iter().map(|(mri, display_name)| Mention { mri, display_name, mention_type: "tag".into() }))
                }),
                Err(e) => log::warn!("tags: {e}"),
            }
        })
        .detach();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Switches to editing one of our messages (a thread reply in progress resumes afterwards).
    pub fn start_edit(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        let parts = richtext::edit_parts(&message.content);
        let text = parts.text;
        // The cursor goes at the end, like Teams.
        let last = text.rsplit('\n').next().unwrap_or_default().chars().count() as u32;
        let end = Position::new(text.matches('\n').count() as u32, last);
        self.editing = Some(message);
        self.links = parts.links;
        self.input.update(cx, |input, cx| {
            input.set_value(with_links(&text, &self.links), window, cx);
            input.set_cursor_position(end, window, cx);
        });
        cx.notify();
    }

    /// Quotes a chat message in the next message ("Reply" in Teams chats).
    pub fn start_quote(&mut self, message: &Message, window: &mut Window, cx: &mut Context<Self>) {
        self.quote = Some(Quote {
            message_id: message.id.clone(),
            sender_mri: message.sender_mri().to_string(),
            sender_name: message.display_name.clone().unwrap_or_default(),
            text: richtext::html_to_plain(&message.content),
        });
        self.editing = None;
        self.focus(window, cx);
        cx.notify();
    }

    /// Replies into a channel thread (`root` = the post id).
    pub fn start_reply(&mut self, root: String, author: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_to = Some((root, author));
        self.editing = None;
        self.focus(window, cx);
        cx.notify();
    }

    /// Esc: leaves edit mode first, then the reply or quote.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.input.update(cx, |input, cx| input.set_value("", window, cx));
        } else {
            self.reply_to = None;
            self.quote = None;
        }
        cx.notify();
    }

    fn on_change(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        // `@query` right at the end of the text opens the mention picker.
        self.mention_query = text
            .rsplit_once('@')
            .filter(|(before, q)| (before.is_empty() || before.ends_with([' ', '\n'])) && !q.contains('\n') && q.len() <= 30)
            .map(|(_, q)| q.to_lowercase());
        if self.editing.is_none() && !text.is_empty() && self.last_typing.is_none_or(|t| t.elapsed() > TYPING_EVERY) {
            self.last_typing = Some(Instant::now());
            self.backend.typing(self.conv.clone());
        }
        cx.notify();
    }

    fn pick_mention(&mut self, mention: Mention, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if let Some((before, _)) = text.rsplit_once('@') {
            let new = format!("{before}@{} ", mention.display_name);
            self.input.update(cx, |input, cx| {
                input.set_value(new, window, cx);
                input.focus(window, cx);
            });
        }
        if !self.mentions.iter().any(|m| m.mri == mention.mri && m.mention_type == mention.mention_type) {
            self.mentions.push(mention);
        }
        self.mention_query = None;
        cx.notify();
    }

    /// Attaches an image (pasted or dropped): a thumbnail until it goes with the next message.
    fn attach_image(&mut self, image: Arc<Image>) -> bool {
        let bytes = image.bytes().to_vec();
        let Ok(size) = imagesize::blob_size(&bytes) else { return false };
        // The original is uploaded; only a small copy is drawn (gpui keeps drawn images decoded).
        let thumb = crate::backend::thumbnail(image, THUMB_MAX_PX);
        self.images.push((PastedImage { bytes, width: size.width as u32, height: size.height as u32 }, thumb));
        true
    }

    /// Paste handler: images are attached (shown as thumbnails until sent); a Teams message link
    /// goes in as its "Sender: preview" text, like Teams (from the copied HTML, else the cache).
    pub fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(url) = item.text().map(|t| t.trim().to_string()).filter(|t| crate::links::target(t).is_some_and(|t| t.message.is_some())) {
            let label = crate::platform::clipboard_html().and_then(|h| crate::links::anchor_text(&h, &url)).or_else(|| self.backend.link_label(&url));
            if let Some(label) = label {
                self.links.push((label.clone(), url.clone()));
                // An atomic token: shown as the label, its text the URL; a space ends the URL.
                // After the paste action returns: the text area is still busy with it.
                let (input, id) = (self.input.clone(), format!("msglink-{}", self.links.len()));
                window.defer(cx, move |window, cx| {
                    input.update(cx, |input, cx| {
                        if input.replace_with_token(InlineToken::new(id, url.clone()).with_label(label), window, cx).is_err() {
                            input.insert(url, window, cx);
                        }
                        input.insert(" ", window, cx);
                    })
                });
                return true;
            }
        }
        let mut handled = false;
        for entry in item.entries() {
            if let ClipboardEntry::Image(image) = entry {
                handled |= self.attach_image(Arc::new(image.clone()));
            }
        }
        if handled {
            cx.notify();
        }
        handled
    }

    /// Files dropped on the conversation or picked with the paperclip: images attach like a
    /// paste, other files upload as attachments; nothing is sent.
    pub fn drop_files(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async move {
            paths
                .iter()
                .map(|p| match dropped_image(p) {
                    Some(format) => Err(read_image(p).ok().map(|bytes| Image::from_bytes(format, bytes))),
                    None => Ok((p.file_name().unwrap_or_default().to_string_lossy().into_owned(), std::fs::read(p))),
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let dropped = read.await;
            this.update_in(cx, |this, window, cx| {
                let mut skipped = false;
                for item in dropped {
                    match item {
                        Err(image) => skipped |= !image.is_some_and(|i| this.attach_image(Arc::new(i))),
                        Ok((name, bytes)) => this.attach_file(name, bytes, window, cx),
                    }
                }
                if skipped {
                    this.error = Some("Couldn't read an image".into());
                }
                this.focus(window, cx);
                cx.notify();
            })
        })
        .detach();
    }

    /// The paperclip (⌥⌘O): the system's open panel, straight away.
    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                _ = this.update_in(cx, |this, window, cx| this.drop_files(paths, window, cx));
            }
        })
        .detach();
    }

    /// Adds a file's chip and starts its upload.
    fn attach_file(&mut self, name: String, bytes: std::io::Result<Vec<u8>>, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.next_file;
        self.next_file += 1;
        let mut chip = FileChip { key, name: name.clone().into(), size: 0, upload: Upload::Uploading };
        let Ok(bytes) = bytes else {
            chip.upload = Upload::Failed("Couldn't read this file".into());
            return self.files.push(chip);
        };
        chip.size = bytes.len() as u64;
        self.files.push(chip);
        let task = self.backend.upload_file(self.conv.clone(), name, bytes);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                if let Some(chip) = this.files.iter_mut().find(|c| c.key == key) {
                    chip.upload.finish(result);
                }
                this.uploads_changed(window, cx);
            })
        })
        .detach();
    }

    /// A pending Send goes once no upload is left in progress (a failed one stops it, with a note).
    fn uploads_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_when_uploaded && ready(&self.files) != Ready::Wait {
            self.send_when_uploaded = false;
            self.submit(window, cx);
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        if self.sending || (text.is_empty() && self.images.is_empty() && self.files.is_empty()) {
            return;
        }
        if self.editing.is_none() {
            match ready(&self.files) {
                Ready::Now => {}
                Ready::Wait => return self.send_when_uploaded = true,
                Ready::Failed => {
                    self.error = Some("Some files couldn't upload: remove them to send".into());
                    return cx.notify();
                }
            }
        }
        self.sending = true;
        self.error = None;
        // Kept until the send succeeds, so a failure (e.g. Wi-Fi drop) doesn't lose the draft.
        let kept = Kept {
            text: text.clone(),
            mentions: self.mentions.clone(),
            links: self.links.clone(),
            images: self.images.clone(),
            files: self.files.clone(),
            editing: self.editing.clone(),
            reply_to: self.reply_to.clone(),
            quote: self.quote.clone(),
        };
        let task = match self.editing.take() {
            Some(message) => self.backend.act(message, Action::Edit(text)),
            None => self.backend.send(
                self.conv.clone(),
                Draft {
                    text,
                    mentions: std::mem::take(&mut self.mentions),
                    links: std::mem::take(&mut self.links),
                    images: self.images.drain(..).map(|(p, _)| p).collect(),
                    files: self.files.drain(..).filter_map(|f| match f.upload {
                        Upload::Done(entry) => Some(entry),
                        _ => None,
                    }).collect(),
                    reply_to: self.reply_to.take().map(|(root, _)| root),
                    quote: self.quote.take(),
                    html: String::new(),
                },
            ),
        };
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        self.last_typing = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                this.sending = false;
                match result {
                    Ok(()) => cx.emit(Sent),
                    Err(e) => {
                        this.error = Some(format!("Not sent: {e}").into());
                        this.restore(kept, window, cx);
                    }
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    /// Puts a draft that failed to send back, unless something new was started meanwhile.
    fn restore(&mut self, kept: Kept, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.read(cx).value().is_empty() || !self.images.is_empty() || !self.files.is_empty() || self.editing.is_some() {
            return;
        }
        self.input.update(cx, |input, cx| input.set_value(with_links(&kept.text, &kept.links), window, cx));
        self.mentions = kept.mentions;
        self.links = kept.links;
        self.images = kept.images;
        self.files = kept.files;
        self.editing = kept.editing;
        self.reply_to = self.reply_to.take().or(kept.reply_to);
        self.quote = self.quote.take().or(kept.quote);
    }

    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<EmojiPicker> {
        let picker = cx.new(|cx| EmojiPicker::new(self.backend.clone(), window, cx));
        cx.subscribe_in(&picker, window, |this, _, Picked(e), window, cx| {
            this.emoji_picker = None;
            this.input.update(cx, |input, cx| {
                input.insert(e.emoji, window, cx);
                input.focus(window, cx);
            });
            cx.notify();
        })
        .detach();
        picker.read(cx).focus_handle(cx).focus(window, cx);
        self.emoji_picker = Some(picker.clone());
        cx.notify();
        picker
    }

    /// Sends a GIF or sticker on its own, like Teams (into the thread being replied to, if any).
    fn send_html(&mut self, html: String, window: &mut Window, cx: &mut Context<Self>) {
        self.gif_picker = None;
        let reply_to = self.reply_to.take().map(|(root, _)| root);
        let task = self.backend.send(self.conv.clone(), Draft { html, reply_to, ..Default::default() });
        self.sending = true;
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(()) => cx.emit(Sent),
                    Err(e) => this.error = Some(format!("Not sent: {e}").into()),
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn open_gif_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<GifPicker> {
        let picker = cx.new(|cx| GifPicker::new(self.backend.clone(), window, cx));
        cx.subscribe_in(&picker, window, |this, _, gif_picker::Picked(html), window, cx| this.send_html(html.clone(), window, cx))
            .detach();
        picker.read(cx).focus_handle(cx).focus(window, cx);
        self.gif_picker = Some(picker.clone());
        cx.notify();
        picker
    }

    fn suggestions(&self) -> Vec<Mention> {
        let Some(q) = &self.mention_query else { return Vec::new() };
        let people = self.members.iter().map(|(mri, name)| Mention { mri: mri.clone(), display_name: name.clone(), mention_type: "person".into() });
        self.groups
            .iter()
            .cloned()
            .chain(people)
            .filter(|m| q.is_empty() || m.display_name.to_lowercase().split_whitespace().any(|w| w.starts_with(q.as_str())))
            .take(MAX_MENTION_SUGGESTIONS)
            .collect()
    }
}

impl Render for Composer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let banner = match (&self.editing, &self.reply_to, &self.quote) {
            (Some(_), _, _) => Some(SharedString::from("Editing message · Esc to cancel")),
            (None, Some((_, author)), _) => Some(format!("Replying to {author} · Esc to cancel").into()),
            (None, None, Some(q)) => {
                let text: String = q.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
                Some(format!("Replying to {}: {text} · Esc to cancel", q.sender_name).into())
            }
            _ => None,
        };
        let suggestions = self.suggestions();
        let weak = cx.entity().downgrade();
        let paste_target = weak.clone();
        let picker = self.emoji_picker.clone();
        let emoji = Popover::new("compose-emoji")
            .anchor(Anchor::BottomLeft)
            .open(picker.is_some())
            .trigger(
                Button::new("compose-emoji-btn")
                    .ghost()
                    .with_size(theme::toolbar_button(cx))
                    .icon(Icon::empty().path("icons/face-slightly-smiling.svg"))
                    .tooltip("Emoji"),
            )
            .on_open_change({
                let weak = weak.clone();
                move |open, window, cx| {
                    _ = weak.update(cx, |this, cx| {
                        if *open {
                            this.open_picker(window, cx);
                        } else {
                            this.emoji_picker = None;
                            cx.notify();
                        }
                    });
                }
            })
            .when_some(picker, |p, picker| p.content(move |_, _, _| picker.clone()));
        let policy = self.backend.policy();
        let gif_picker = self.gif_picker.clone();
        let gifs = (policy.gifs || policy.stickers).then(|| {
            let tip = match (policy.gifs, policy.stickers) {
                (true, true) => "GIFs and stickers",
                (true, false) => "GIFs",
                _ => "Stickers",
            };
            Popover::new("compose-gif")
                .anchor(Anchor::BottomLeft)
                .open(gif_picker.is_some())
                .trigger(Button::new("compose-gif-btn").ghost().with_size(theme::toolbar_button(cx)).icon(Icon::empty().path("icons/sticker.svg")).tooltip(tip))
                .on_open_change({
                    let weak = weak.clone();
                    move |open, window, cx| {
                        _ = weak.update(cx, |this, cx| {
                            if *open {
                                this.open_gif_picker(window, cx);
                            } else {
                                this.gif_picker = None;
                                cx.notify();
                            }
                        });
                    }
                })
                .when_some(gif_picker, |p, picker| p.content(move |_, _, _| picker.clone()))
        });

        div()
            .flex_none()
            .px(theme::PANE_KEYLINE)
            .pb(SPACE_4)
            .pt(SPACE_2)
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .key_context("Composer")
            .on_action(cx.listener(|this, _: &AttachFiles, window, cx| this.pick_files(window, cx)))
            // Capture: the textarea's own Up (cursor up) would take it first.
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                if this.editing.is_none() && this.images.is_empty() && this.files.is_empty() && this.input.read(cx).value().is_empty() {
                    cx.stop_propagation();
                    cx.emit(EditLast(this.reply_to.as_ref().map(|(root, _)| root.clone())));
                }
            }))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" && (this.editing.is_some() || this.reply_to.is_some() || this.quote.is_some()) {
                    this.cancel(window, cx);
                }
            }))
            .when(!suggestions.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .py(SPACE_1)
                        .children(suggestions.into_iter().enumerate().map(|(i, mention)| {
                            let kind = group_label(&mention.mention_type);
                            div()
                                .id(("mention", i))
                                .px(SPACE_3)
                                .py(SPACE_1)
                                .flex()
                                .gap(SPACE_2)
                                .text_sm()
                                .cursor_pointer()
                                .hover(|d| d.bg(theme.list_hover))
                                .child(mention.display_name.clone())
                                .children(kind.map(|k| div().text_color(theme.muted_foreground).child(k)))
                                .on_click(cx.listener(move |this, _, window, cx| this.pick_mention(mention.clone(), window, cx)))
                        })),
                )
            })
            .children(banner.map(|b| div().text_xs().text_color(theme.primary).child(b)))
            .when(!self.images.is_empty(), |d| {
                d.child(div().flex().gap(SPACE_2).children(self.images.iter().enumerate().map(|(i, (_, image))| {
                    div()
                        .id(("pasted", i))
                        .relative()
                        .child(img(image.clone()).h(rems(4.)).rounded(px(4.)))
                        .child(
                            div()
                                .id(("remove-pasted", i))
                                .absolute()
                                .top_0()
                                .right_0()
                                .px(SPACE_1)
                                .text_xs()
                                .bg(theme.background)
                                .cursor_pointer()
                                .child("✕")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.images.len() {
                                        this.images.remove(i);
                                    }
                                    cx.notify();
                                })),
                        )
                })))
            })
            .when(!self.files.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(SPACE_2).children(self.files.iter().map(|f| {
                    let (status, detail) = match &f.upload {
                        Upload::Uploading => (AttachmentStatus::Uploading, SharedString::from("Uploading…")),
                        Upload::Done(_) => (AttachmentStatus::Complete, file_size(f.size).into()),
                        Upload::Failed(e) => (AttachmentStatus::Failed, e.clone()),
                    };
                    let key = f.key;
                    Attachment::new()
                        .id(("file-chip", key as usize))
                        .status(status)
                        .media(AttachmentMedia::new().child(Icon::new(Lucide::FileText)))
                        .content(AttachmentContent::new().title(AttachmentTitle::new(f.name.clone())).description(AttachmentDescription::new(detail)))
                        .on_remove({
                            let weak = weak.clone();
                            move |_, window, cx| {
                                _ = weak.update(cx, |this, cx| {
                                    this.files.retain(|f| f.key != key);
                                    this.uploads_changed(window, cx);
                                });
                            }
                        })
                })))
            })
            // A rounded field (Messages): the actions sit inside it, at its right, so nothing clips when narrow.
            .child(
                div()
                    .flex()
                    .items_end()
                    .pl(SPACE_1)
                    .rounded(px(18.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(theme.background)
                    .when(self.editing.is_some() || self.reply_to.is_some() || self.quote.is_some(), |d| d.border_color(theme.primary))
                    .child(div().flex_1().min_w_0().child(Textarea::new(&self.input).appearance(false).token(link_token).on_paste(move |item, window, cx| {
                        paste_target.upgrade().is_some_and(|c| c.update(cx, |c, cx| c.paste(item, window, cx)))
                    })))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(SPACE_1)
                            .p(SPACE_1)
                            .child(
                                Button::new("compose-attach")
                                    .ghost()
                                    .with_size(theme::toolbar_button(cx))
                                    .icon(Lucide::Paperclip)
                                    .tooltip("Attach files (⌥⌘O)")
                                    .on_click(cx.listener(|this, _, window, cx| this.pick_files(window, cx))),
                            )
                            .child(emoji)
                            .children(gifs)
                            .child(
                                // Send in the accent: the one primary action here.
                                Button::new("compose-send")
                                    .primary()
                                    .rounded(px(16.))
                                    .with_size(theme::toolbar_button(cx))
                                    .icon(Lucide::SendHorizontal)
                                    .tooltip("Send (Enter) · Shift+Enter for a new line")
                                    .loading(self.sending || self.send_when_uploaded)
                                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                            ),
                    ),
            )
            .children(self.error.clone().map(|e| div().text_xs().text_color(theme.danger).font_weight(FontWeight::MEDIUM).child(e)))
            .on_mouse_down(gpui::MouseButton::Left, {
                let weak = weak.clone();
                move |_, window, cx| {
                    if let Some(c) = weak.upgrade() {
                        c.update(cx, |c, cx| c.focus(window, cx));
                    }
                }
            })
    }
}

/// A file's size like Finder: "12 KB", "3.4 MB".
fn file_size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// A composer thumbnail is 4 rem tall: 256 px covers Retina at 200 % zoom.
const THUMB_MAX_PX: u32 = 256;

/// The format a dropped file attaches as (HEIC is converted to JPEG); `None`: not an image.
fn dropped_image(path: &Path) -> Option<ImageFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" | "heic" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        _ => return None,
    })
}

/// A dropped image's bytes; HEIC (iPhone photos) goes through macOS `sips`, as nothing here decodes it.
fn read_image(path: &Path) -> std::io::Result<Vec<u8>> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("heic")) {
        return std::fs::read(path);
    }
    // A random name claimed with create_new, so nothing can plant the output path first.
    use std::hash::{BuildHasher, Hasher};
    let random = std::hash::RandomState::new().build_hasher().finish();
    let out = std::env::temp_dir().join(format!("parley-drop-{}-{random:016x}.jpg", std::process::id()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&out)?;
    let status = std::process::Command::new("sips").args(["-s", "format", "jpeg"]).arg(path).arg("--out").arg(&out).output().map(|o| o.status);
    let bytes = match status {
        Ok(s) if s.success() => std::fs::read(&out),
        Ok(_) => Err(std::io::Error::other("sips failed")),
        Err(e) => Err(e),
    };
    _ = std::fs::remove_file(&out);
    bytes
}

/// The message Up edits: our newest editable one, in thread `root` (a channel reply box), among
/// a channel's posts (`root` None in a channel), or anywhere in a chat.
pub fn last_editable<'a>(messages: &'a [Message], me: &str, is_channel: bool, root: Option<&str>) -> Option<&'a Message> {
    messages
        .iter()
        .filter(|m| m.sender_mri().ends_with(me) && !m.is_deleted() && matches!(m.message_type.as_str(), "RichText/Html" | "Text"))
        .filter(|m| {
            let thread = m.thread_root().filter(|r| *r != m.id);
            match root {
                Some(root) => thread == Some(root) && m.id != root,
                None => !is_channel || thread.is_none(),
            }
        })
        .max_by_key(|m| m.arrival_ms())
}

/// What a group mention is, next to its name in the suggestions.
fn group_label(mention_type: &str) -> Option<&'static str> {
    match mention_type {
        "team" => Some("Team"),
        "channel" => Some("Channel"),
        "tag" => Some("Tag"),
        "everyone" => Some("Everyone in this chat"),
        _ => None,
    }
}

/// The group mentions Teams offers in `conv`, and a channel's team id: in a channel the team
/// and its channels (this one first), in a group chat Everyone.
pub fn group_mentions(sidebar: &Sidebar, conv: &str) -> (Vec<Mention>, Option<String>) {
    let mention = |mri: &str, name: &str, kind: &str| Mention { mri: mri.into(), display_name: name.into(), mention_type: kind.into() };
    if let Some((team, channel)) = sidebar.channel(conv) {
        let others = team.channels.iter().filter(|c| c.id != channel.id && !c.is_archived);
        let channels = std::iter::once(channel).chain(others).map(|c| mention(&c.id, &c.display_name, "channel"));
        let groups = std::iter::once(mention(&team.id, &team.display_name, "team")).chain(channels).collect();
        return (groups, Some(team.id.clone()));
    }
    let group_chat = sidebar.chats.iter().any(|c| c.id == conv && !c.is_one_on_one && c.members.len() > 2);
    (if group_chat { vec![mention(conv, "Everyone", "everyone")] } else { Vec::new() }, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_core::csa::{Channel, Chat, Member, Team};

    #[test]
    fn groups_for_channels_and_group_chats() {
        let channel = |id: &str, name: &str, general: bool| Channel { id: id.into(), display_name: name.into(), is_general: general, ..Default::default() };
        let team = Team {
            id: "19:t@thread.tacv2".into(),
            display_name: "Go-to-Market".into(),
            channels: vec![channel("19:t@thread.tacv2", "General", true), channel("19:c@thread.tacv2", "Chat", false)],
            ..Default::default()
        };
        let members = (0..3).map(|i| Member { mri: format!("8:orgid:{i}"), ..Default::default() }).collect();
        let chats = vec![Chat { id: "19:g@thread.v2".into(), members, ..Default::default() }];
        let sidebar = Sidebar { teams: vec![team], chats, ..Default::default() };
        let (groups, team) = group_mentions(&sidebar, "19:c@thread.tacv2");
        let shown: Vec<_> = groups.iter().map(|m| (m.display_name.as_str(), m.mention_type.as_str(), m.mri.as_str())).collect();
        assert_eq!(
            shown,
            [("Go-to-Market", "team", "19:t@thread.tacv2"), ("Chat", "channel", "19:c@thread.tacv2"), ("General", "channel", "19:t@thread.tacv2")]
        );
        assert_eq!(team.as_deref(), Some("19:t@thread.tacv2"));
        let (groups, team) = group_mentions(&sidebar, "19:g@thread.v2");
        assert_eq!((groups[0].mention_type.as_str(), groups[0].mri.as_str(), team), ("everyone", "19:g@thread.v2", None));
        assert!(group_mentions(&sidebar, "19:x@unq.gbl.spaces").0.is_empty());
    }

    #[test]
    fn up_edits_our_newest_editable_message() {
        let m = |id: &str, from: &str, kind: &str, root: Option<&str>| Message {
            id: id.into(),
            from: format!("https://x/contacts/{from}"),
            message_type: kind.into(),
            root_message_id: root.map(Into::into),
            ..Default::default()
        };
        let mut deleted = m("6", "8:orgid:me", "RichText/Html", None);
        deleted.properties = serde_json::json!({"deletetime": 1});
        let chat = [
            m("1", "8:orgid:me", "Text", None),
            m("2", "8:orgid:me", "RichText/Html", None),
            m("3", "8:orgid:jane", "RichText/Html", None),
            m("4", "8:orgid:me", "ThreadActivity/AddMember", None),
            m("5", "8:orgid:me", "Event/Call", None),
            deleted,
        ];
        let pick = |msgs: &[Message], channel, root| last_editable(msgs, "me", channel, root).map(|m| m.id.clone());
        assert_eq!(pick(&chat, false, None).as_deref(), Some("2"), "skips others', system and deleted");
        assert_eq!(pick(&chat[2..], false, None), None, "nothing of ours");
        let channel = [
            m("10", "8:orgid:me", "RichText/Html", Some("10")),
            m("11", "8:orgid:me", "RichText/Html", Some("10")),
            m("20", "8:orgid:jane", "RichText/Html", Some("20")),
            m("21", "8:orgid:me", "RichText/Html", Some("20")),
            m("30", "8:orgid:jane", "RichText/Html", None),
        ];
        assert_eq!(pick(&channel, true, None).as_deref(), Some("10"), "posts only");
        assert_eq!(pick(&channel, true, Some("10")).as_deref(), Some("11"), "a reply in that thread, not its post");
        assert_eq!(pick(&channel, true, Some("20")).as_deref(), Some("21"));
        assert_eq!(pick(&channel, true, Some("30")), None);
    }

    #[test]
    fn links_become_tokens() {
        let (a, b) = ("https://teams.microsoft.com/l/message/19:a@thread.v2/1", "https://teams.microsoft.com/l/message/19:a@thread.v2/2");
        let text = format!("see {a} and {b} and {a}");
        let links = vec![("Ann: hi".to_string(), a.to_string()), ("Bob: yo".to_string(), b.to_string()), ("Ann: hi".to_string(), a.to_string()), ("Gone".into(), "https://x/l/message/9".into())];
        let content = with_links(&text, &links);
        assert_eq!(content.text().as_ref(), text);
        let spans: Vec<_> = content.tokens().iter().map(|t| (&text[t.range()], t.token().label().to_string())).collect();
        assert_eq!(spans, vec![(a, "Ann: hi".to_string()), (b, "Bob: yo".to_string()), (a, "Ann: hi".to_string())]);
    }

    #[test]
    fn file_chips_upload_then_send() {
        let chip = |key, upload| FileChip { key, name: "a.pdf".into(), size: 1, upload };
        let mut up = Upload::Uploading;
        up.finish(Ok(serde_json::json!({"fileName": "a.pdf"})));
        assert_eq!(up, Upload::Done(serde_json::json!({"fileName": "a.pdf"})));
        up.finish(Err("late".into()));
        assert!(matches!(up, Upload::Done(_)), "a finished upload keeps its result");
        let mut failed = Upload::Uploading;
        failed.finish(Err("Your OneDrive is full".into()));
        assert_eq!(failed, Upload::Failed("Your OneDrive is full".into()));
        assert_eq!(ready(&[]), Ready::Now);
        assert_eq!(ready(&[chip(0, up.clone())]), Ready::Now);
        assert_eq!(ready(&[chip(0, up.clone()), chip(1, Upload::Uploading)]), Ready::Wait);
        assert_eq!(ready(&[chip(0, Upload::Uploading), chip(1, failed)]), Ready::Failed, "a failure stops the send at once");
        assert_eq!((file_size(999), file_size(12_345), file_size(3_400_000)), ("999 bytes".into(), "12 KB".into(), "3.4 MB".into()));
    }

    #[test]
    fn dropped_files_attach_only_images() {
        let kind = |p: &str| dropped_image(Path::new(p));
        assert_eq!(kind("/a/shot.PNG"), Some(ImageFormat::Png));
        assert_eq!(kind("photo.jpeg"), Some(ImageFormat::Jpeg));
        assert_eq!(kind("IMG_1.heic"), Some(ImageFormat::Jpeg), "converted first");
        assert_eq!(kind("a.gif"), Some(ImageFormat::Gif));
        assert_eq!(kind("a.webp"), Some(ImageFormat::Webp));
        assert_eq!(kind("report.pdf"), None);
        assert_eq!(kind("png"), None, "no extension");
    }
}
