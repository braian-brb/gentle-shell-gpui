//! zanagsu: a helper's thread as its own tab: the Agents dialog's "Open in
//! tab" when the helper runs in no pane host's pane. It reuses the agent tab's
//! own rendering (the Agents panel's Chat tab) and draws it again every
//! second, read only.

use std::cell::Cell;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::v_flex;
use gpui_kit::*;

use super::SessionView;
use super::agents::empty_state;
use crate::shared::language;

/// How often the tab draws the thread on screen again.
const CHAT_TAB_POLL: Duration = Duration::from_secs(1);

pub struct SubagentChatView {
    /// The agent tab whose thread this shows; gone, the tab says so.
    parent: WeakEntity<SessionView>,
    /// The helper's id in that tab's helpers.
    helper: String,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Kept at the thread's end while this holds true.
    stick: Cell<bool>,
    /// What the chat held and how far it scrolled when last drawn.
    seen: Cell<(usize, Pixels)>,
    _poll: Task<()>,
}

impl Focusable for SubagentChatView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SubagentChatView {
    pub fn new(parent: Entity<SessionView>, helper: String, cx: &mut Context<Self>) -> Self {
        // The thread on screen of the agent tab is this one's while it shows.
        parent.update(cx, |view, cx| {
            view.set_chat_tab_helper(Some(helper.clone()), cx);
        });
        let poll = cx.spawn(async move |this, cx| {
            loop {
                // perf3 48: on the shared frame grid, with the indicators.
                cx.background_executor()
                    .timer(super::view::grid_wait(CHAT_TAB_POLL))
                    .await;
                crate::shared::diagnostics::tick();
                let shown = this
                    .update(cx, |this, cx| {
                        let helper = this.helper.clone();
                        let parent = this.parent.clone();
                        let kept = parent
                            .update(cx, |view, cx| {
                                view.set_chat_tab_helper(Some(helper), cx);
                            })
                            .is_ok();
                        // Draw again: the thread may have grown.
                        cx.notify();
                        kept
                    })
                    .unwrap_or(false);
                if !shown {
                    break;
                }
            }
        });
        Self {
            parent: parent.downgrade(),
            helper,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            stick: Cell::new(true),
            seen: Cell::new((usize::MAX, px(0.))),
            _poll: poll,
        }
    }

    /// zanagsu: keep the chat at its end as it grows, exactly as the Agents
    /// panel's does: unless the person scrolled up (the offset moved off the
    /// end while neither the thread, `sig`, nor its height changed); back at
    /// the end, it follows again.
    fn stick(&self, sig: usize) {
        let handle = &self.scroll;
        let max = handle.max_offset().y;
        let at_end = handle.offset().y <= -max + px(4.);
        let (last_sig, last_max) = self.seen.get();
        if self.stick.get() {
            if !at_end && sig == last_sig && max == last_max {
                self.stick.set(false);
            }
        } else if at_end {
            self.stick.set(true);
        }
        if self.stick.get() {
            handle.scroll_to_bottom();
        }
        self.seen.set((sig, max));
    }
}

impl Render for SubagentChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let helper = self.helper.clone();
        let parent = self.parent.clone();
        let (body, sig) = parent
            .update(cx, |view, cx| {
                (
                    view.chat_tab_element(&helper, cx),
                    view.chat_tab_len(&helper),
                )
            })
            .unwrap_or_else(|_| {
                (
                    empty_state(
                        IconName::MessageSquare,
                        language::text(cx, "session.agents.tab_gone"),
                    ),
                    0,
                )
            });
        self.stick(sig);
        v_flex()
            .id("subagent-chat")
            .debug_selector(|| "subagent-chat".into())
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p_3()
            .child(body)
    }
}
