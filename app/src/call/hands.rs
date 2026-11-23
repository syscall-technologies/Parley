//! Raise hand and reactions in a call (docs/calling.md §5f): the call bar's Raise and React,
//! the hand on tiles and in the participants list, "N raised hands", and reactions floating
//! up a tile. Hands come from the roster (`publishedStates`), reactions from `receiveMessage`.

use crate::theme::{SPACE_1, SPACE_2, SPACE_3};
use std::time::{Duration, Instant};

use gpui::{Animation, AnimationExt as _, AnyElement, Context, ElementId, div, prelude::*, px, rgb};
use teams_core::calling::Participant;

use super::CallView;
use crate::video_tile::Person;

/// Teams' React menu, in its order: wire name, emoji, label.
pub const REACTIONS: [(&str, &str, &str); 5] =
    [("like", "👍", "Like"), ("heart", "❤️", "Love"), ("applause", "👏", "Applause"), ("laugh", "😆", "Laugh"), ("surprised", "😮", "Surprised")];

/// How long a reaction floats up its tile.
const FLOAT: Duration = Duration::from_millis(2600);
const HAND: u32 = 0xffb900;
const MENU: u32 = 0x2e2e2e;

pub fn emoji(name: &str) -> Option<&'static str> {
    REACTIONS.iter().find(|r| r.0 == name).map(|r| r.1)
}

/// Our hand as shown: what we last asked for until the roster agrees, then the roster's.
#[derive(Debug, Default)]
pub struct MyHand {
    pending: Option<bool>,
}

impl MyHand {
    pub fn raised(&self, roster: bool) -> bool {
        self.pending.unwrap_or(roster)
    }

    /// Raise or lower: returns the new state to ask for.
    pub fn press(&mut self, roster: bool) -> bool {
        let up = !self.raised(roster);
        self.pending = Some(up);
        up
    }

    /// A roster arrived: once it says what we asked for, it is the truth again.
    pub fn roster(&mut self, roster: bool) {
        if self.pending == Some(roster) {
            self.pending = None;
        }
    }

    pub fn failed(&mut self) {
        self.pending = None;
    }
}

/// Raised hands in the order of raising (`typeRank`): MRIs. Our own (`me`) is listed when `mine`
/// says so, at its roster rank, or last while the roster hasn't caught up.
pub fn raised_hands<'a>(roster: &'a [Participant], me: &'a str, mine: bool) -> Vec<&'a str> {
    let mut hands: Vec<(u64, &str)> = roster.iter().filter(|p| p.mri != me).filter_map(|p| Some((p.hand.as_ref()?.rank, p.mri.as_str()))).collect();
    if mine {
        hands.push((roster.iter().find(|p| p.mri == me).and_then(|p| p.hand.as_ref()).map_or(u64::MAX, |h| h.rank), me));
    }
    hands.sort_by_key(|h| h.0);
    hands.into_iter().map(|h| h.1).collect()
}

/// A reaction floating up a tile: `tile` is `None` for our own tile, else the sender's MRI
/// (ours for our other devices' tiles).
#[derive(Debug, Clone, PartialEq)]
pub struct Floating {
    pub id: u64,
    pub tile: Option<String>,
    pub emoji: &'static str,
    pub at: Instant,
}

#[derive(Debug, Default)]
pub struct Reactions {
    list: Vec<Floating>,
    next: u64,
}

impl Reactions {
    /// Adds one; unknown names (not in Teams' menu) are dropped.
    pub fn push(&mut self, tile: Option<String>, name: &str, now: Instant) -> bool {
        let Some(emoji) = emoji(name) else { return false };
        self.next += 1;
        self.list.push(Floating { id: self.next, tile, emoji, at: now });
        true
    }

    /// Drops those done floating.
    pub fn prune(&mut self, now: Instant) {
        self.list.retain(|f| now.duration_since(f.at) < FLOAT);
    }

    pub fn on(&self, person: &Person) -> impl Iterator<Item = &Floating> {
        let tile = (!person.me).then_some(person.mri.as_str());
        self.list.iter().filter(move |f| f.tile.as_deref() == tile)
    }
}

/// Raise hand and reactions: our hand, the floating reactions, the React menu.
#[derive(Default)]
pub struct State {
    pub mine: MyHand,
    pub reactions: Reactions,
    pub menu_open: bool,
}

impl CallView {
    /// The roster says our hand (the user's, from any of our devices) is up.
    fn roster_hand(&self) -> bool {
        self.roster.iter().any(|p| p.mri == self.me && p.hand.is_some())
    }

    pub(super) fn hand_raised(&self) -> bool {
        self.hands.mine.raised(self.roster_hand())
    }

    /// Whether `person`'s tile or row shows a raised hand (the hand is per user: our other
    /// devices' tiles don't).
    pub(super) fn person_hand(&self, person: &Person) -> bool {
        if person.me {
            return self.hand_raised();
        }
        person.mri != self.me && self.roster.iter().any(|p| p.mri == person.mri && p.hand.is_some())
    }

    /// Names with raised hands, first raised first.
    pub(super) fn raised_names(&self) -> Vec<String> {
        let people = self.people();
        raised_hands(&self.roster, &self.me, self.hand_raised())
            .into_iter()
            .map(|mri| if mri == self.me { "You".to_string() } else { people.iter().find(|p| p.mri == mri).map_or(String::new(), |p| p.name.clone()) })
            .collect()
    }

    pub(super) fn on_roster_hands(&mut self) {
        let roster = self.roster_hand();
        self.hands.mine.roster(roster);
    }

    pub(super) fn toggle_hand(&mut self, cx: &mut Context<Self>) {
        let roster = self.roster_hand();
        let up = self.hands.mine.press(roster);
        self.handle.set_hand(up);
        cx.notify();
    }

    /// A reaction on a tile, and a redraw once it is done floating.
    pub(super) fn show_reaction(&mut self, tile: Option<String>, name: &str, cx: &mut Context<Self>) {
        if !self.hands.reactions.push(tile, name, Instant::now()) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLOAT).await;
            let _ = this.update(cx, |view, cx| {
                view.hands.reactions.prune(Instant::now());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn react(&mut self, name: &'static str, cx: &mut Context<Self>) {
        self.handle.react(name);
        self.show_reaction(None, name, cx);
    }

    /// Raise / Lower hand in the call bar, lit while raised.
    pub(super) fn hand_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let connected = matches!(self.phase, super::Phase::InCall(_));
        let raised = self.hand_raised();
        Self::bar_button("call-hand", "icons/hand.svg", if raised { "Lower" } else { "Raise" }, connected)
            .when(raised, |d| d.text_color(rgb(HAND)))
            .when(connected, |d| d.on_click(cx.listener(|view, _, _, cx| view.toggle_hand(cx))))
            .when(!connected, |d| d.cursor_default())
            .into_any_element()
    }

    /// React, with Teams' five reactions in a menu under it.
    pub(super) fn react_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let connected = matches!(self.phase, super::Phase::InCall(_));
        let menu = self.hands.menu_open.then(|| {
            let items = REACTIONS.iter().map(|&(name, emoji, label)| {
                div()
                    .id(ElementId::Name(format!("call-react-{name}").into()))
                    .px(SPACE_2)
                    .py(SPACE_1)
                    .rounded(px(4.))
                    .text_xl()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x3d3d3d)))
                    .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(label).build(window, cx))
                    .child(emoji)
                    .on_click(cx.listener(move |view, _, _, cx| view.react(name, cx)))
            });
            gpui::deferred(
                gpui::anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("call-react-menu")
                        .mb(SPACE_2)
                        .flex()
                        .gap(SPACE_1)
                        .p(SPACE_1)
                        .rounded(px(8.))
                        .bg(rgb(MENU))
                        .shadow_lg()
                        .children(items)
                        .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                            view.hands.menu_open = false;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1)
        });
        div()
            .relative()
            .child(
                Self::bar_button("call-react", "icons/face-slightly-smiling.svg", "React", connected)
                    .when(connected, |d| {
                        d.on_click(cx.listener(|view, _, _, cx| {
                            view.hands.menu_open = !view.hands.menu_open;
                            cx.notify();
                        }))
                    })
                    .when(!connected, |d| d.cursor_default()),
            )
            .children(menu)
            .into_any_element()
    }

    /// "✋ N raised hands" over the stage, in the order of raising; opens People.
    pub(super) fn hands_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let names = self.raised_names();
        let n = names.len();
        (n > 0).then(|| {
            div()
                .id("call-raised-hands")
                .absolute()
                .top(px(8.))
                .left(px(16.))
                .max_w(px(420.))
                .px(SPACE_3)
                .py(SPACE_1)
                .rounded(px(16.))
                .bg(rgb(MENU))
                .text_sm()
                .cursor_pointer()
                .truncate()
                .child(format!("✋ {n} raised hand{}: {}", if n == 1 { "" } else { "s" }, names.join(", ")))
                .on_click(cx.listener(|view, _, _, cx| view.show_side(super::Side::People, cx)))
                .into_any_element()
        })
    }

    /// The raised hand and the floating reactions over `person`'s tile of `size`.
    pub fn tile_overlay(&self, person: &Person, size: (f32, f32)) -> AnyElement {
        // Settings › Animations off, or Reduce Motion: the reaction shows in place, without floating up.
        let animate = self.settings.animations && !crate::platform::reduce_motion();
        let floats = self.hands.reactions.on(person).map(|f| {
            let rise = size.1 * 0.6;
            let float = div()
                .absolute()
                .bottom(px(16.))
                .left(px(size.0 / 2. - 18. + (f.id % 3) as f32 * 12. - 12.))
                .text_size(px(32.))
                .child(f.emoji);
            if !animate {
                return float.into_any_element();
            }
            float
                .with_animation(ElementId::Name(format!("call-float-{}", f.id).into()), Animation::new(FLOAT), move |d, t| {
                    d.bottom(px(16. + rise * t)).opacity(if t < 0.7 { 1. } else { (1. - t) / 0.3 })
                })
                .into_any_element()
        });
        div()
            .absolute()
            .inset_0()
            .when(self.person_hand(person), |d| {
                d.child(div().absolute().top_2().left_2().size(px(28.)).rounded_full().bg(rgb(HAND)).flex().items_center().justify_center().child("✋"))
            })
            .children(floats)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_core::calling::Hand;

    fn p(mri: &str, rank: Option<u64>) -> Participant {
        Participant { mri: mri.into(), name: mri.into(), state: "active".into(), endpoints: vec![], hand: rank.map(|rank| Hand { rank, state_id: format!("s-{mri}") }) }
    }

    #[test]
    fn hands_are_listed_in_raising_order() {
        let roster = [p("8:b", Some(900)), p("8:a", Some(100)), p("8:c", None), p("8:me", Some(500))];
        assert_eq!(raised_hands(&roster, "8:me", true), ["8:a", "8:me", "8:b"]);
        assert_eq!(raised_hands(&roster, "8:me", false), ["8:a", "8:b"], "ours lowered here, roster not yet updated");
        // Raised here, the roster doesn't have it yet: last.
        assert_eq!(raised_hands(&roster[..2], "8:me", true), ["8:a", "8:b", "8:me"]);
        assert!(raised_hands(&[], "8:me", false).is_empty());
    }

    #[test]
    fn my_hand_follows_the_press_until_the_roster_agrees() {
        let mut h = MyHand::default();
        assert!(!h.raised(false));
        assert!(h.press(false), "raise");
        h.roster(false); // a roster from before the raise (a mute...)
        assert!(h.raised(false));
        h.roster(true);
        assert!(h.raised(true));
        assert!(!h.press(true), "lower");
        assert!(!h.raised(true));
        h.failed();
        assert!(h.raised(true), "the server kept it up");
        // Raised from another of our devices.
        assert!(MyHand::default().raised(true));
    }

    #[test]
    fn reactions_float_on_their_tile_then_go() {
        let mut r = Reactions::default();
        let t0 = Instant::now();
        assert!(r.push(None, "like", t0));
        assert!(r.push(Some("8:jane".into()), "applause", t0));
        assert!(!r.push(Some("8:jane".into()), "wow", t0), "not in Teams' menu");
        let person = |mri: &str, me: bool| Person { mri: mri.into(), name: String::new(), muted: false, talking: false, camera: None, me };
        assert_eq!(r.on(&person("8:me", true)).map(|f| f.emoji).collect::<Vec<_>>(), ["👍"]);
        assert_eq!(r.on(&person("8:jane", false)).map(|f| f.emoji).collect::<Vec<_>>(), ["👏"]);
        assert_eq!(r.on(&person("8:me", false)).count(), 0, "our other device's tile");
        r.prune(t0 + FLOAT / 2);
        assert_eq!(r.list.len(), 2);
        r.prune(t0 + FLOAT);
        assert!(r.list.is_empty());
    }

    #[test]
    fn menu_has_teams_five_reactions() {
        let names: Vec<&str> = REACTIONS.iter().map(|r| r.0).collect();
        assert_eq!(names, teams_core::calling::REACTIONS);
        assert_eq!(emoji("heart"), Some("❤️"));
    }
}
