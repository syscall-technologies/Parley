//! The meeting chat next to the call: Chat in the call bar opens the meeting's thread in the
//! side panel (the usual conversation view, so sending works as in any chat), with an unread
//! badge while the panel is closed. One side panel at a time, as in Teams.

use crate::theme::{SPACE_1};
use gpui::{AnyElement, Context, Entity, div, prelude::*, px, rgb};
use gpui_component::ActiveTheme as _;
use teams_core::chat::Message;

use super::{CallView, Side};
use crate::conversation::{ConversationView, OpenLink};

const BADGE: u32 = 0xc4314b;

/// The meeting's chat thread, its view while the panel is open, and what came in meanwhile.
#[derive(Default)]
pub struct MeetingChat {
    thread: Option<String>,
    members: Vec<(String, String)>,
    pub view: Option<Entity<ConversationView>>,
    unread: usize,
}

/// A new message that counts for the badge: someone else's text, not an event (call started,
/// member added...) and not an edit, reaction or delete.
pub fn counts_as_unread(message: &Message, new: bool, me: &str) -> bool {
    new && !message.sender_mri().ends_with(me) && !message.is_deleted() && matches!(message.message_type.as_str(), "RichText/Html" | "Text" | "RichText")
}

impl CallView {
    /// The meeting chat (`19:meeting_…`) and its members (for @mentions).
    pub fn set_chat(&mut self, thread: String, members: Vec<(String, String)>) {
        self.chat.thread = Some(thread);
        self.chat.members = members;
    }

    /// A message in any conversation (from the shell): the open panel reloads, a closed one counts.
    pub fn chat_message(&mut self, conv: &str, message: &Message, new: bool, cx: &mut Context<Self>) {
        if self.chat.thread.as_deref() != Some(conv) {
            return;
        }
        match &self.chat.view {
            Some(view) => view.update(cx, |view, cx| view.reload(cx)),
            None if counts_as_unread(message, new, &self.backend.me) => {
                self.chat.unread += 1;
                cx.notify();
            }
            None => {}
        }
    }

    /// Our window came to the front or went back: the open chat's read receipts wait for it.
    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if let Some(view) = &self.chat.view {
            view.update(cx, |view, _| view.set_window_active(active));
        }
    }

    /// People or Chat; pressing the open one closes it. The chat view lives while its panel is
    /// open (so it marks the chat read only then).
    pub(super) fn show_side(&mut self, side: Side, cx: &mut Context<Self>) {
        self.side = if self.side == side { Side::None } else { side };
        self.chat.view = None;
        if self.side == Side::Chat
            && let Some(thread) = self.chat.thread.clone()
        {
            let (backend, title, members) = (self.backend.clone(), self.title.clone(), self.chat.members.clone());
            let view = cx.new(|cx| {
                let mut view = ConversationView::new(backend, thread, title, members, false, true, cx);
                view.headerless = true;
                view
            });
            // Teams deep links go to the browser here: opening a chat in-app would hide the call.
            cx.subscribe(&view, |_, _, e: &OpenLink, cx| cx.open_url(&e.0)).detach();
            self.chat.view = Some(view);
            self.chat.unread = 0;
        }
        cx.notify();
    }

    /// The open chat in the side panel, in the app's theme (the stage's white text stays out).
    pub(super) fn chat_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.chat.view.clone().filter(|_| self.side == Side::Chat)?;
        let header = self.panel_header("Meeting chat", Side::Chat, cx);
        let theme = cx.theme();
        Some(
            div()
                .w(px(super::PANEL_W))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .bg(crate::theme::palette(cx).chat_bg)
                .text_color(theme.foreground)
                .border_l_1()
                .border_color(theme.border)
                .child(header)
                .child(div().flex_1().min_h_0().child(view))
                .into_any_element(),
        )
    }

    /// Chat in the call bar with the unread count; only for meetings (a test call has no chat).
    pub(super) fn chat_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.chat.thread.as_ref()?;
        let unread = self.chat.unread;
        Some(
            div()
                .relative()
                .child(Self::selected(Self::bar_button("call-chat", "icons/message-square.svg", "Chat", true), self.side == Side::Chat).on_click(cx.listener(|view, _, _, cx| view.show_side(Side::Chat, cx))))
                .when(unread > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .right(px(12.))
                            .min_w(px(16.))
                            .h(px(16.))
                            .px(SPACE_1)
                            .rounded_full()
                            .bg(rgb(BADGE))
                            .text_xs()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if unread > 99 { "99+".to_string() } else { unread.to_string() }),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_counts_others_new_text_only() {
        let m = |from: &str, kind: &str| Message { id: "1".into(), from: format!("https://x/contacts/8:orgid:{from}"), message_type: kind.into(), ..Default::default() };
        assert!(counts_as_unread(&m("jane", "RichText/Html"), true, "me"));
        assert!(counts_as_unread(&m("jane", "Text"), true, "me"));
        assert!(!counts_as_unread(&m("me", "RichText/Html"), true, "me"), "ours");
        assert!(!counts_as_unread(&m("jane", "RichText/Html"), false, "me"), "edit or reaction");
        assert!(!counts_as_unread(&m("jane", "Event/Call"), true, "me"), "call started");
        assert!(!counts_as_unread(&m("jane", "ThreadActivity/AddMember"), true, "me"));
    }
}
