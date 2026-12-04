//! Memory: browse and search Engram, Gentle Shell's persistent memory, over
//! its local HTTP API (`gentle-engram` talks to the same server). Read-only:
//! the agent owns writes through `mem_save` / `mem_update`.
//!
//! `client` talks HTTP to Engram, `view` renders; the protocol model and
//! decoding live in `gentle_core::engram`. Opened from a session's Engram
//! status it starts on that project and memory ([`MemoryTarget`]).

mod client;
mod view;

use std::path::PathBuf;

use gentle_core::engram::{MemoryTarget, Observation, RECENT_PAGE};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use crate::shared::language;

pub enum MemoryEvent {
    Close,
}

pub struct MemoryView {
    cwd: PathBuf,
    docked: bool,
    project: Option<String>,
    all_projects: bool,
    query: Entity<InputState>,
    items: Vec<Observation>,
    /// The search the list shows (empty: the newest), and how many of the
    /// newest it asked for.
    listed: String,
    shown: usize,
    /// Engram holds older observations than the list shows.
    more: bool,
    selected: Option<i64>,
    /// The memory the screen was opened on, until the first load shows it.
    focus: Option<i64>,
    /// That memory, when it sits on top of the list from outside the pages
    /// loaded; loading more keeps it there until a page holds it.
    extra: Option<i64>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    error: Option<String>,
    loading: bool,
    _load: Task<()>,
    _subscription: Subscription,
    /// Re-set the search's prompt when the interface language changes: the
    /// docked copy of this view is made once and kept.
    _language: Subscription,
}

impl EventEmitter<MemoryEvent> for MemoryView {}

impl MemoryView {
    /// `target`: start on that project's memories, with that memory selected.
    pub fn new(
        cwd: PathBuf,
        target: MemoryTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(language::text(cx, "memory.search.placeholder"))
        });
        let subscription = cx.subscribe_in(&query, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.reload(cx);
            }
        });
        let language_subscription = cx
            .observe_global_in::<language::InterfaceLanguage>(window, |this, window, cx| {
                this.refresh_placeholder(window, cx)
            });
        let mut this = Self {
            cwd,
            docked: false,
            project: target.project,
            all_projects: false,
            query,
            items: Vec::new(),
            listed: String::new(),
            shown: RECENT_PAGE,
            more: false,
            selected: target.observation,
            focus: target.observation,
            extra: None,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            error: None,
            loading: false,
            _load: Task::ready(()),
            _subscription: subscription,
            _language: language_subscription,
        };
        this.reload(cx);
        this
    }

    /// Reuse the same memory model in the narrow workspace sidebar.
    pub fn new_docked(cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(cwd, MemoryTarget::default(), window, cx);
        view.docked = true;
        view
    }

    /// A language chosen later: the search keeps the prompt it was made with
    /// until it is given the new one.
    fn refresh_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = language::text(cx, "memory.search.placeholder");
        self.query.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx)
        });
        cx.notify();
    }

    /// The scope and search from the start: the newest page, or the matches.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.listed = self.query.read(cx).value().to_string();
        self.shown = RECENT_PAGE;
        self.load(None, cx);
    }

    /// The next page of older observations for the same listing.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || !self.more {
            return;
        }
        self.shown += RECENT_PAGE;
        let kept = self
            .extra
            .and_then(|id| self.items.iter().find(|o| o.id == id).cloned());
        self.load(kept, cx);
    }

    /// `kept`: the memory on top from outside the pages, kept as is.
    fn load(&mut self, kept: Option<Observation>, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let known = self.project.clone();
        let all = self.all_projects;
        let query = self.listed.clone();
        let shown = self.shown;
        let focus = self.focus.take();
        // The request runs off the UI thread: its errors carry these words.
        let words = client::Words {
            not_running: language::text(cx, "memory.error.not_running"),
            answered: language::text(cx, "memory.error.answered_prefix"),
            without_json: language::text(cx, "memory.error.without_json"),
        };
        self.loading = true;
        self._load = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let project = known.or_else(|| client::current_project(&cwd, &words));
                    let page = match (all, project.as_deref()) {
                        (true, _) => client::load(None, &query, shown, &words),
                        (false, Some(project)) => {
                            client::load(Some(project), &query, shown, &words)
                        }
                        // Engram has no project for this folder, so it has
                        // no memories of its own: "This project" stays empty
                        // rather than falling back to every project's.
                        (false, None) => Ok((Vec::new(), false)),
                    };
                    // The memory the screen opened on shows even when the
                    // pages loaded don't hold it.
                    let page = page.map(|(mut items, more)| {
                        let missing = |id: i64| !items.iter().any(|o| o.id == id);
                        let extra = match kept {
                            Some(observation) => missing(observation.id).then_some(observation),
                            None => focus
                                .filter(|id| missing(*id))
                                .and_then(|id| client::observation(id, &words)),
                        };
                        let extra_id = extra.as_ref().map(|o| o.id);
                        if let Some(observation) = extra {
                            items.insert(0, observation);
                        }
                        (items, more, extra_id)
                    });
                    (project, page)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.project = result.0;
                match result.1 {
                    Ok((items, more, extra)) => {
                        this.error = None;
                        this.more = more;
                        this.extra = extra;
                        if !this
                            .selected
                            .is_some_and(|id| items.iter().any(|o| o.id == id))
                        {
                            this.selected = items.first().map(|o| o.id);
                        }
                        this.items = items;
                        if let Some(index) = focus
                            .filter(|id| this.selected == Some(*id))
                            .and_then(|id| this.items.iter().position(|o| o.id == id))
                        {
                            this.list_scroll.scroll_to_item(index);
                        }
                    }
                    Err(error) => {
                        this.error = Some(error);
                        this.more = false;
                        this.extra = None;
                        this.items.clear();
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }
}
