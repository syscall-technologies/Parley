//! Chat management in the conversation header, like Teams: the "…" menu (the list row's
//! menu), Rename for group chats (pencil next to the title), and the people panel (member
//! count button): members, Add people, Remove, Leave. Changes go out as `ChatCmd` events.

use crate::theme::{SPACE_1, SPACE_2, SPACE_3};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, EventEmitter, FontWeight, PromptLevel, SharedString, Window, div, px, rems};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu, PopupMenu};
use gpui_component::{ActiveTheme, Sizable};
use gpui_kit_assets::IconName as Lucide;
use teams_core::search::PersonHit;

use crate::backend::{Backend, ChatOp};

pub type MenuFn = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// A change the shell applies (`Backend::manage_chat`), then resyncs the chat list.
pub struct ChatCmd(pub ChatOp);

pub struct ChatManage {
    backend: Arc<Backend>,
    /// The "…" menu: the same as the chat list row's.
    menu: Option<MenuFn>,
    /// Group chats: pencil to rename, and the people panel.
    group: bool,
    /// Members (MRI, name), ourselves included.
    roster: Vec<(String, SharedString)>,
    rename: Option<Entity<InputState>>,
    panel_open: bool,
    /// The panel's "Add people" box and its matches.
    add: Option<Entity<InputState>>,
    hits: Vec<PersonHit>,
    query: String,
}

impl EventEmitter<ChatCmd> for ChatManage {}

impl ChatManage {
    pub fn new(backend: Arc<Backend>) -> Self {
        Self { backend, menu: None, group: false, roster: Vec::new(), rename: None, panel_open: false, add: None, hits: Vec::new(), query: String::new() }
    }

    pub fn set(&mut self, menu: Option<MenuFn>, group: bool, roster: Vec<(String, SharedString)>, cx: &mut Context<Self>) {
        self.menu = menu;
        self.group = group;
        self.roster = roster;
        cx.notify();
    }

    /// The title, with Teams' pencil after it in group chats; the rename box while renaming.
    pub fn render_title(&mut self, title: SharedString, cx: &mut Context<Self>) -> AnyElement {
        if let Some(input) = &self.rename {
            return div().w(rems(20.)).child(Input::new(input).small()).into_any_element();
        }
        let label = div().min_w_0().truncate().text_lg().font_weight(FontWeight::SEMIBOLD).child(title.clone());
        if !self.group {
            return label.into_any_element();
        }
        let pencil = Button::new("chat-rename").ghost().xsmall().icon(Lucide::Pencil).tooltip("Rename group chat").on_click(cx.listener(
            move |this, _, window, cx| {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Enter a name for this group chat").default_value(title.clone()));
                cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        let name = input.read(cx).value().trim().to_string();
                        this.rename = None;
                        if !name.is_empty() {
                            cx.emit(ChatCmd(ChatOp::Rename(name)));
                        }
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.rename = None;
                        cx.notify();
                    }
                    _ => {}
                })
                .detach();
                input.update(cx, |i, cx| i.focus(window, cx));
                this.rename = Some(input);
                cx.notify();
            },
        ));
        div().min_w_0().flex().items_center().gap(SPACE_1).child(label).child(pencil).into_any_element()
    }

    /// Right side of the header: the member count (group chats) and "…".
    pub fn render_buttons(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let people = self.group.then(|| {
            Button::new("chat-people")
                .ghost()
                .small()
                .icon(Lucide::Users)
                .label(self.roster.len().to_string())
                .tooltip("View and add participants")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.panel_open = !this.panel_open;
                    cx.notify();
                }))
        });
        let more = self.menu.clone().map(|menu| {
            Button::new("chat-more")
                .ghost()
                .small()
                .icon(Lucide::Ellipsis)
                .tooltip("More options")
                .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |m, w, cx| menu(m, w, cx))
        });
        div().flex_none().flex().items_center().gap(SPACE_1).children(people).children(more).into_any_element()
    }

    /// Teams' people flyout under the header: members with Remove, Add people, Leave.
    pub fn render_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.panel_open || !self.group {
            return None;
        }
        let me = self.backend.me.clone();
        let theme = cx.theme();
        let row = |id: SharedString| div().id(id).px(SPACE_3).py(SPACE_1).flex().items_center().gap(SPACE_2).text_sm().rounded(px(4.));
        let mut members = div().id("people-list").max_h(rems(20.)).overflow_y_scroll().flex().flex_col();
        for (mri, name) in &self.roster {
            let mine = mri.ends_with(&me);
            let label = if mine { format!("{name} (You)") } else { name.to_string() };
            let remove = (!mine).then(|| {
                let (mri, name) = (mri.clone(), name.clone());
                Button::new(SharedString::from(format!("remove-{mri}"))).ghost().xsmall().icon(Lucide::X).tooltip("Remove from chat").on_click(
                    cx.listener(move |_, _, window, cx| {
                        let question = format!("Remove {name} from the chat?");
                        let answer = window.prompt(PromptLevel::Warning, &question, None, &["Remove", "Cancel"], cx);
                        let mri = mri.clone();
                        cx.spawn(async move |this, cx| {
                            if answer.await == Ok(0) {
                                let _ = this.update(cx, |_, cx| cx.emit(ChatCmd(ChatOp::Member(mri, false))));
                            }
                        })
                        .detach();
                    }),
                )
            });
            members = members.child(
                row(SharedString::from(format!("member-{mri}")))
                    .hover(|d| d.bg(theme.list_hover))
                    .child(crate::avatar::sized(crate::avatar::person(&self.backend, Some(mri), name), crate::theme::AVATAR_MD))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .children(remove),
            );
        }
        let add = match &self.add {
            Some(input) => {
                let hits = self.hits.iter().filter(|h| !self.roster.iter().any(|(m, _)| m == &h.mri)).map(|h| {
                    let mri = h.mri.clone();
                    row(SharedString::from(format!("add-{}", h.mri)))
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.list_hover))
                        .child(crate::avatar::sized(crate::avatar::person(&self.backend, Some(&h.mri), &h.name), crate::theme::AVATAR_MD))
                        .child(div().flex_1().min_w_0().flex().flex_col().child(div().truncate().child(h.name.clone())).child(
                            div().truncate().text_xs().text_color(theme.muted_foreground).child(h.email.clone()),
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.add = None;
                            this.hits.clear();
                            cx.emit(ChatCmd(ChatOp::Member(mri.clone(), true)));
                            cx.notify();
                        }))
                });
                div().px(SPACE_3).py(SPACE_1).flex().flex_col().gap(SPACE_1).child(Input::new(input).small()).children(hits).into_any_element()
            }
            None => row("people-add".into())
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child(gpui_component::Icon::new(Lucide::UserPlus).size_4())
                .child("Add people")
                .on_click(cx.listener(|this, _, window, cx| this.start_adding(window, cx)))
                .into_any_element(),
        };
        let leave = row("people-leave".into())
            .cursor_pointer()
            .hover(|d| d.bg(theme.list_hover))
            .child(gpui_component::Icon::new(Lucide::LogOut).size_4())
            .child("Leave")
            .on_click(cx.listener(|_, _, window, cx| {
                let answer = window.prompt(
                    PromptLevel::Warning,
                    "Leave the chat?",
                    Some("You'll no longer get messages from this chat. Others will see that you left."),
                    &["Leave", "Cancel"],
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    if answer.await == Ok(0) {
                        let _ = this.update(cx, |this, cx| cx.emit(ChatCmd(ChatOp::Member(format!("8:orgid:{}", this.backend.me), false))));
                    }
                })
                .detach();
            }));
        Some(
            div()
                .id("people-panel")
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.panel_open = false;
                    this.add = None;
                    cx.notify();
                }))
                .absolute()
                .top(rems(3.5))
                .right(rems(1.5))
                .w(rems(18.75))
                .py(SPACE_2)
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .shadow_lg()
                .flex()
                .flex_col()
                .child(div().px(SPACE_3).pb(SPACE_1).text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("People ({})", self.roster.len())))
                .child(members)
                .child(div().h(px(1.)).my(SPACE_1).bg(theme.border))
                .child(add)
                .child(leave)
                .into_any_element(),
        )
    }

    fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Enter a name or email"));
        cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = input.read(cx).value().trim().to_string();
                this.search(query, cx);
            }
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.add = Some(input);
        cx.notify();
    }

    /// People matches after a short pause, like the chat list's search box.
    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query.clone();
        self.hits.clear();
        cx.notify();
        if query.chars().count() < 2 {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let Ok(Some(task)) = this.update(cx, |this, _| (this.query == query).then(|| this.backend.search_people(query.clone()))) else { return };
            let hits = task.await.ok().and_then(|r| r.ok()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.query == query {
                    this.hits = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
