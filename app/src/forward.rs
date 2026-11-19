//! Teams' "Forward this message" dialog: pick a chat or channel, add an optional message.

use crate::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_6};
use std::sync::Arc;

use gpui::{Context, Entity, EventEmitter, FocusHandle, FontWeight, KeyDownEvent, SharedString, Subscription, Window, div, prelude::*, px, rems};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme, Disableable, Icon, IconName, Sizable};
use teams_core::chat::Message;
use teams_core::richtext;

use crate::backend::Backend;

/// How many matches the "To" box lists.
const MAX_MATCHES: usize = 8;

/// Forwarded to the named chat or channel.
pub struct Forwarded(pub SharedString);

/// Cancel, Escape or a click outside.
pub struct ForwardClosed;

pub struct ForwardDialog {
    backend: Arc<Backend>,
    message: Message,
    /// Chats and channels: (conversation id, title).
    targets: Vec<(String, SharedString)>,
    to: Entity<InputState>,
    note: Entity<InputState>,
    picked: Option<usize>,
    sending: bool,
    error: Option<SharedString>,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl EventEmitter<Forwarded> for ForwardDialog {}
impl EventEmitter<ForwardClosed> for ForwardDialog {}

impl ForwardDialog {
    /// `message.conversation_id` must be set (the server forwards from there).
    pub fn new(backend: Arc<Backend>, message: Message, targets: Vec<(String, SharedString)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let to = cx.new(|cx| InputState::new(window, cx).placeholder("Enter a name, group or channel"));
        let note = cx.new(|cx| InputState::new(window, cx).placeholder("Add a message"));
        // Enter in "To" picks the first match.
        let subscription = cx.subscribe_in(&to, window, |dialog, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                if let Some(&ix) = matches(&dialog.targets, &input.read(cx).value()).first() {
                    dialog.pick(ix, window, cx);
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        to.update(cx, |i, cx| i.focus(window, cx));
        Self { backend, message, targets, to, note, picked: None, sending: false, error: None, focus: cx.focus_handle(), _subscription: subscription }
    }

    fn pick(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = Some(ix);
        self.note.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some((target, title)) = self.picked.and_then(|ix| self.targets.get(ix)).cloned() else { return };
        if self.sending {
            return;
        }
        self.sending = true;
        self.error = None;
        let note = self.note.read(cx).value().to_string();
        let task = self.backend.forward(self.message.clone(), target, note);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            this.update(cx, |dialog, cx| match result {
                Ok(()) => cx.emit(Forwarded(title)),
                Err(e) => {
                    dialog.sending = false;
                    dialog.error = Some(format!("Couldn't forward the message: {e}").into());
                    cx.notify();
                }
            })
        })
        .detach();
        cx.notify();
    }
}

/// Targets whose title has every word of `query` (any case), in list order.
fn matches(targets: &[(String, SharedString)], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    targets
        .iter()
        .enumerate()
        .filter(|(_, (_, title))| {
            let title = title.to_lowercase();
            words.iter().all(|w| title.contains(w.as_str()))
        })
        .map(|(ix, _)| ix)
        .take(MAX_MATCHES)
        .collect()
}

impl Render for ForwardDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let picked = self.picked.and_then(|ix| self.targets.get(ix)).map(|(_, t)| t.clone());
        let to_row = match picked {
            Some(title) => div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .px(SPACE_2)
                .py(SPACE_1)
                .rounded(px(4.))
                .bg(theme.secondary)
                .text_sm()
                .child(title)
                .child(
                    Button::new("forward-unpick")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Close))
                        .on_click(cx.listener(|dialog, _, window, cx| {
                            dialog.picked = None;
                            dialog.to.update(cx, |i, cx| i.focus(window, cx));
                            cx.notify();
                        })),
                )
                .into_any_element(),
            None => Input::new(&self.to).into_any_element(),
        };
        let found = if self.picked.is_none() { matches(&self.targets, &self.to.read(cx).value()) } else { Vec::new() };
        let list = (!found.is_empty()).then(|| {
            div().flex().flex_col().py(SPACE_1).rounded(px(6.)).border_1().border_color(theme.border).children(found.into_iter().map(|ix| {
                div()
                    .id(("forward-target", ix))
                    .px(SPACE_3)
                    .py(SPACE_1)
                    .text_sm()
                    .truncate()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(self.targets[ix].1.clone())
                    .on_click(cx.listener(move |dialog, _, window, cx| dialog.pick(ix, window, cx)))
            }))
        });
        let m = &self.message;
        let text = richtext::html_to_plain(&m.content).split_whitespace().collect::<Vec<_>>().join(" ");
        let original = div()
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .px(SPACE_3)
            .py(SPACE_2)
            .rounded(px(4.))
            .border_l_4()
            .border_color(theme.border)
            .bg(theme.secondary)
            .text_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(m.display_name.clone().unwrap_or_default()))
            .child(div().line_clamp(3).child(text));
        let panel = div()
            .id("forward-panel")
            .occlude()
            .w(rems(35.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(SPACE_3)
            .p(SPACE_6)
            .rounded(px(8.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().text_lg().font_weight(FontWeight::BOLD).child("Forward this message"))
            .child(div().flex().items_center().gap(SPACE_3).child(div().text_sm().child("To:")).child(div().flex_1().child(to_row)))
            .children(list)
            .child(div().flex().flex_col().gap(SPACE_2).p(SPACE_3).rounded(px(6.)).border_1().border_color(theme.border).child(Input::new(&self.note)).child(original))
            .children(self.error.clone().map(|e| div().text_xs().text_color(theme.danger).child(e)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(SPACE_2)
                    .child(Button::new("forward-cancel").outline().label("Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(ForwardClosed))))
                    .child(
                        Button::new("forward-send")
                            .primary()
                            .label(if self.sending { "Forwarding…" } else { "Forward" })
                            .disabled(self.picked.is_none() || self.sending)
                            .on_click(cx.listener(|dialog, _, _, cx| dialog.send(cx))),
                    ),
            );
        div()
            .id("forward-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.4))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(ForwardClosed);
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ForwardClosed)))
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_every_word_any_case() {
        let t = |s: &str| (s.to_string(), SharedString::from(s.to_string()));
        let targets = [t("Sebastien Marchal (You)"), t("Ops › General"), t("Ann Lee"), t("Ops › Alerts")];
        assert_eq!(matches(&targets, "ops"), [1, 3]);
        assert_eq!(matches(&targets, "GEN ops"), [1]);
        assert_eq!(matches(&targets, "you"), [0]);
        assert!(matches(&targets, "  ").is_empty() && matches(&targets, "zzz").is_empty());
    }
}
