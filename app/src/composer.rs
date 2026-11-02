//! Message composer: Enter sends, Shift+Enter breaks the line, markdown subset,
//! `@` mentions, pasted images, emoji picker, edit mode, typing notifications.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, ClipboardEntry, ClipboardItem, Context, Entity, EventEmitter, FontWeight, Image, SharedString,
    Subscription, Window, div, img, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme, Icon, Sizable};
use teams_core::chat::{Message, Quote};
use teams_core::richtext;

use crate::backend::{Action, Backend, Draft, PastedImage};
use crate::emoji_picker::{EmojiPicker, Picked};

/// Teams sends "is typing" at most this often while you type.
const TYPING_EVERY: Duration = Duration::from_secs(4);
const MAX_MENTION_SUGGESTIONS: usize = 6;

/// Emitted after a message was sent or edited, so the conversation reloads from the cache.
pub struct Sent;

pub struct Composer {
    backend: Arc<Backend>,
    conv: String,
    /// People that can be @mentioned: (mri, display name).
    members: Vec<(String, String)>,
    input: Entity<TextareaState>,
    mentions: Vec<(String, String)>,
    /// Current `@query` being typed, if any.
    mention_query: Option<String>,
    images: Vec<(PastedImage, Arc<Image>)>,
    editing: Option<Message>,
    reply_to: Option<(String, SharedString)>,
    quote: Option<Quote>,
    last_typing: Option<Instant>,
    sending: bool,
    error: Option<SharedString>,
    /// Open emoji picker; a pick goes in at the cursor.
    emoji_picker: Option<Entity<EmojiPicker>>,
    _subscription: Subscription,
}

impl EventEmitter<Sent> for Composer {}

/// What was in the composer when Send was pressed.
struct Kept {
    text: String,
    mentions: Vec<(String, String)>,
    images: Vec<(PastedImage, Arc<Image>)>,
    editing: Option<Message>,
    reply_to: Option<(String, SharedString)>,
    quote: Option<Quote>,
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
        Self {
            backend,
            conv,
            members,
            input,
            mentions: Vec::new(),
            mention_query: None,
            images: Vec::new(),
            editing: None,
            reply_to: None,
            quote: None,
            last_typing: None,
            sending: false,
            error: None,
            emoji_picker: None,
            _subscription: subscription,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Switches to editing one of our messages.
    pub fn start_edit(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        let text = richtext::edit_parts(&message.content).text;
        self.editing = Some(message);
        self.reply_to = None;
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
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

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_editing = self.editing.take().is_some();
        self.reply_to = None;
        self.quote = None;
        if was_editing {
            self.input.update(cx, |input, cx| input.set_value("", window, cx));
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

    fn pick_mention(&mut self, mri: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if let Some((before, _)) = text.rsplit_once('@') {
            let new = format!("{before}@{name} ");
            self.input.update(cx, |input, cx| {
                input.set_value(new, window, cx);
                input.focus(window, cx);
            });
        }
        if !self.mentions.iter().any(|(m, _)| *m == mri) {
            self.mentions.push((mri, name));
        }
        self.mention_query = None;
        cx.notify();
    }

    /// Paste handler: images are attached (shown as thumbnails until sent).
    pub fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut handled = false;
        for entry in item.entries() {
            if let ClipboardEntry::Image(image) = entry {
                let bytes = image.bytes().to_vec();
                let Ok(size) = imagesize::blob_size(&bytes) else { continue };
                let pasted = PastedImage { bytes, width: size.width as u32, height: size.height as u32 };
                self.images.push((pasted, Arc::new(image.clone())));
                handled = true;
            }
        }
        if handled {
            cx.notify();
        }
        handled
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        if self.sending || (text.is_empty() && self.images.is_empty()) {
            return;
        }
        self.sending = true;
        self.error = None;
        // Kept until the send succeeds, so a failure (e.g. Wi-Fi drop) doesn't lose the draft.
        let kept = Kept {
            text: text.clone(),
            mentions: self.mentions.clone(),
            images: self.images.clone(),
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
                    images: self.images.drain(..).map(|(p, _)| p).collect(),
                    reply_to: self.reply_to.take().map(|(root, _)| root),
                    quote: self.quote.take(),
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
        if !self.input.read(cx).value().is_empty() || !self.images.is_empty() || self.editing.is_some() {
            return;
        }
        self.input.update(cx, |input, cx| input.set_value(kept.text, window, cx));
        self.mentions = kept.mentions;
        self.images = kept.images;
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

    fn suggestions(&self) -> Vec<(String, String)> {
        let Some(q) = &self.mention_query else { return Vec::new() };
        self.members
            .iter()
            .filter(|(_, name)| name.to_lowercase().split_whitespace().any(|w| w.starts_with(q.as_str())) || q.is_empty())
            .take(MAX_MENTION_SUGGESTIONS)
            .cloned()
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
                    .xsmall()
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

        div()
            .flex_none()
            .px_6()
            .pb_4()
            .pt_2()
            .flex()
            .flex_col()
            .gap_1()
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
                        .py_1()
                        .children(suggestions.into_iter().enumerate().map(|(i, (mri, name))| {
                            let label = name.clone();
                            div()
                                .id(("mention", i))
                                .px_3()
                                .py_1()
                                .text_sm()
                                .cursor_pointer()
                                .hover(|d| d.bg(theme.list_hover))
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pick_mention(mri.clone(), name.clone(), window, cx)
                                }))
                        })),
                )
            })
            .children(banner.map(|b| div().text_xs().text_color(theme.primary).child(b)))
            .when(!self.images.is_empty(), |d| {
                d.child(div().flex().gap_2().children(self.images.iter().enumerate().map(|(i, (_, image))| {
                    div()
                        .id(("pasted", i))
                        .relative()
                        .child(img(image.clone()).h(px(64.)).rounded(px(4.)))
                        .child(
                            div()
                                .id(("remove-pasted", i))
                                .absolute()
                                .top_0()
                                .right_0()
                                .px_1()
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
            .child(
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .border_b_2()
                    .when(self.editing.is_some() || self.reply_to.is_some() || self.quote.is_some(), |d| d.border_color(theme.primary))
                    .child(Textarea::new(&self.input).on_paste(move |item, _window, cx| {
                        paste_target.upgrade().is_some_and(|c| c.update(cx, |c, cx| c.paste(item, cx)))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex().items_center().gap_1().child(emoji).child(if self.sending {
                        "Sending…"
                    } else {
                        "Enter to send · Shift+Enter for a new line · **bold** _italic_ `code`"
                    }))
                    .children(self.error.clone().map(|e| div().text_color(theme.danger).font_weight(FontWeight::MEDIUM).child(e))),
            )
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
