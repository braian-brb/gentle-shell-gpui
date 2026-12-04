//! Session lookup, layout snapshots and debounced saving.

use super::*;

impl Workspace {
    pub(super) fn active_cwd(&self, cx: &App) -> PathBuf {
        self.focused_pane()
            .and_then(|id| self.panes.get(&id))
            .map(|pane| self.pane_cwd(pane, cx))
            .unwrap_or_else(|| self.root())
    }

    /// The agent the screens act on: the focused pane's, else the first agent
    /// in the tab, else any in the workspace.
    pub(super) fn active_session(&self) -> Option<Entity<SessionView>> {
        let session = |id: &PaneId| self.panes.get(id).and_then(|p| p.session.clone());
        let tab = self.tab()?;
        tab.focused()
            .and_then(|id| session(&id))
            .or_else(|| tab.leaves().iter().find_map(session))
            .or_else(|| {
                // Unbuilt tabs have no panes, so they are skipped.
                self.space()?
                    .tabs
                    .iter()
                    .flat_map(|t| t.leaves())
                    .find_map(|id| session(&id))
            })
    }

    /// Build the current workspace's first unbuilt tab holding an agent when
    /// no built tab has one, so [`Self::active_session`] finds it.
    pub(super) fn ensure_agent_built(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_session().is_some() {
            return;
        }
        let unbuilt = self.space().and_then(|space| {
            space.tabs.iter().position(|tab| {
                tab.state.unbuilt().is_some_and(|saved| {
                    saved
                        .layout
                        .leaves()
                        .iter()
                        .any(|pane| pane.kind == PaneKind::Agent)
                })
            })
        });
        if let Some(index) = unbuilt {
            self.ensure_tab_built(self.current, index, window, cx);
        }
    }

    /// Build and start [`Self::active_session`]'s backend when a screen opens
    /// on it: it can sit in a tab not shown, or not built, yet (when the shown
    /// tab has no agent).
    pub(super) fn start_active_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_agent_built(window, cx);
        if let Some(session) = self.active_session() {
            session.update(cx, |s, cx| s.ensure_started(window, cx));
        }
    }

    pub(super) fn sessions(&self) -> Vec<Entity<SessionView>> {
        self.panes
            .values()
            .filter_map(|p| p.session.clone())
            .collect()
    }

    // ── Persistence ─────────────────────────────────────────────────────────

    pub(super) fn saved_pane(&self, id: PaneId, cx: &App) -> Option<SavedPane> {
        let pane = self.panes.get(&id)?;
        // zanagsu: a follow tab shows a pane host's pane; the sidebar opens it
        // again, so it is never part of a saved layout (patch 14).
        if pane.follow {
            return None;
        }
        // #77: a terminal attached to a host pane goes with it; one whose
        // pane is gone is not saved.
        let zterm = self
            .zterm_link
            .terminals
            .iter()
            .find(|(_, shown)| **shown == id)
            .map(|(host, _)| *host);
        if let Some(host) = zterm
            && self.zterm_link.listed()
            && !self.zterm_link.rows().iter().any(|row| row.id == host)
        {
            return None;
        }
        let zterm_key = zterm.and_then(|host| {
            let row = self.zterm_link.rows().iter().find(|row| row.id == host)?;
            Some(crate::features::zterm_link::row_key(row))
        });
        let zterm = zterm.and_then(|host| Some((self.zterm_link.session()?.to_string(), host)));
        Some(SavedPane {
            zterm,
            zterm_key,
            kind: pane.item.kind,
            cwd: self.pane_cwd(pane, cx),
            path: pane.path.clone(),
            // A canvas keeps its floating agent's conversation.
            session: match &pane.session {
                Some(session) => session.read(cx).session_file(),
                None if pane.item.kind == PaneKind::Canvas => pane.session_file.clone(),
                None => None,
            },
            title: pane
                .session
                .as_ref()
                .and_then(|session| session.read(cx).named_title()),
            keep: pane
                .item
                .view
                .clone()
                .downcast::<crate::features::terminal::TerminalView>()
                .ok()
                .and_then(|v| v.read(cx).keep_key().map(str::to_string)),
        })
    }

    /// zanagsu (#76): the zterm pane whose follow tab is in front.
    pub(super) fn zterm_front(&self) -> Option<u64> {
        let pane = self.focused_pane()?;
        self.zterm_link
            .panes
            .iter()
            .find(|(_, shown)| **shown == pane)
            .map(|(host, _)| *host)
    }

    /// zanagsu (#76): the layout is saved when the zterm mirror's part of it
    /// changed (a space chosen on the rail, a chat closed, another pane in
    /// front), which no tab change saves by itself.
    pub(super) fn zterm_save_if_moved(&mut self, cx: &mut Context<Self>) {
        let saved = self.zterm_link.saved(self.zterm_front());
        if saved != self.zterm_link.last_saved {
            self.zterm_link.last_saved = saved;
            self.schedule_save(cx);
        }
    }

    pub(super) fn snapshot(&self, cx: &App) -> SavedState {
        let workspaces = self
            .spaces
            .iter()
            .map(|space| {
                let (tabs, active_tab) =
                    saved_tabs(&space.tabs, space.active, |id| self.saved_pane(id, cx));
                SavedWorkspace {
                    name: space.name.clone(),
                    root: space.root.clone(),
                    tabs,
                    active_tab,
                    last_active: space.last_active,
                    badge: space.badge,
                    sidebar_expanded: space.sidebar_expanded,
                }
            })
            .collect();
        SavedState {
            version: workspaces::VERSION,
            current: self.current,
            workspaces,
            sidebar: self.sidebar_visible,
            tab_layout: self.tab_layout,
            tabs_sidebar_width: self.tabs_sidebar_width,
            files_sidebar_width: self.files_sidebar_width,
            sidebar_compact: self.sidebar_compact,
            tabs_sidebar_hidden: self.tabs_sidebar_hidden,
            presentation: Some(self.presentation_snapshot(cx)),
            recent_folders: self.recent_folders.clone(),
            zterm: self.zterm_link.saved(self.zterm_front()),
        }
    }

    /// A language chosen later: the tab search keeps the prompt it was made
    /// with until it is given the new one, and every title is read again.
    pub(super) fn refresh_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = language::text(cx, "workspace.tabs.search_placeholder");
        self.tab_search.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx)
        });
        self.refresh_titles(cx);
        cx.notify();
    }

    /// Re-renders when a pane's title or busy state changed, and saves a
    /// new title, so a tab restored later shows it.
    pub(super) fn refresh_titles(&mut self, cx: &mut Context<Self>) {
        let (mut changed, mut renamed) = (false, false);
        for pane in self.panes.values_mut() {
            let before = pane.title.clone();
            changed |= pane.sync_chrome(cx);
            renamed |= pane.title != before;
        }
        if renamed {
            self.schedule_save(cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn save_now(&mut self, cx: &App) {
        self.save_task = None;
        let snapshot = self.snapshot(cx);
        // zanagsu: what a hot reload parked for a tab that is gone ends now.
        #[cfg(feature = "hot")]
        retain_kept(&snapshot);
        if let Err(err) = workspaces::save(&snapshot) {
            eprintln!("gentle-shell-gpui: could not save workspaces: {err}");
        }
    }

    /// Save soon, at most once per half second.
    pub(super) fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.save_task.is_some() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |this, cx| this.save_now(cx));
        }));
    }

    // ── Actions ─────────────────────────────────────────────────────────────
}

/// One tab as saved. A tab that was never built is written back exactly as
/// it was restored; a built one is described from its live panes (`pane`),
/// dropping those that can't be described.
/// zanagsu: the tabs a layout keeps and which of them is the active one.
/// A tab of follow panes only is never saved, so `active` (an index into
/// every tab) is counted again among the saved ones: before, a follow tab
/// in front shifted the index and another tab came back focused. An active
/// tab that is not saved leaves the saved tab before it focused.
fn saved_tabs(
    tabs: &[Tab],
    active: usize,
    pane: impl Fn(PaneId) -> Option<SavedPane>,
) -> (Vec<SavedTab>, usize) {
    let mut saved = Vec::new();
    let mut active_saved = 0;
    for (ix, tab) in tabs.iter().enumerate() {
        let Some(tab) = saved_tab(tab, &pane) else {
            continue;
        };
        if ix <= active {
            active_saved = saved.len();
        }
        saved.push(tab);
    }
    (saved, active_saved)
}

fn saved_tab(tab: &Tab, pane: impl Fn(PaneId) -> Option<SavedPane>) -> Option<SavedTab> {
    let (tree, focused) = match &tab.state {
        TabState::Unbuilt(saved) => {
            return Some(SavedTab {
                pinned: tab.pinned,
                ..saved.clone()
            });
        }
        TabState::Built { tree, focused } => (tree, *focused),
    };
    let kept: Vec<PaneId> = tree
        .leaves()
        .into_iter()
        .filter(|id| pane(*id).is_some())
        .collect();
    Some(SavedTab {
        pinned: tab.pinned,
        layout: tree.filter_map(&mut |id| pane(*id))?,
        focused: kept.iter().position(|id| *id == focused).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        PaneKind, PaneTree, SavedPane, SavedTab, Tab, TabState, kept_wanted, saved_tab, saved_tabs,
    };
    use crate::shared::pane::SplitAxis;

    fn pane(kind: PaneKind, folder: &str) -> SavedPane {
        SavedPane {
            keep: None,
            zterm: None,
            zterm_key: None,
            kind,
            cwd: PathBuf::from(folder),
            path: None,
            session: None,
            title: None,
        }
    }

    fn unbuilt(id: usize, pinned: bool) -> Tab {
        Tab {
            id,
            pinned,
            state: TabState::Unbuilt(SavedTab {
                layout: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.3,
                    first: Box::new(PaneTree::Leaf(pane(PaneKind::Agent, "/a"))),
                    second: Box::new(PaneTree::Leaf(pane(PaneKind::Terminal, "/b"))),
                },
                pinned,
                focused: 1,
            }),
        }
    }

    /// A tab never shown is written back as restored, even though no live
    /// pane can describe it.
    #[test]
    fn an_unbuilt_tab_is_saved_unchanged() {
        let tab = unbuilt(1, false);
        let expected = tab.state.unbuilt().cloned();
        assert_eq!(saved_tab(&tab, |_| None), expected);
    }

    /// Pinning an unbuilt tab (the only thing that can change it) is kept
    /// and nothing else moves.
    #[test]
    fn pinning_an_unbuilt_tab_changes_only_its_pin() {
        let mut tab = unbuilt(1, false);
        let before = tab.state.unbuilt().cloned().unwrap();
        tab.pinned = true;
        let saved = saved_tab(&tab, |_| None).unwrap();
        assert!(saved.pinned);
        assert_eq!(saved.layout, before.layout);
        assert_eq!(saved.focused, before.focused);
    }

    /// A built tab is described from its live panes, as before: panes that
    /// can't be described are dropped and focus follows the kept ones.
    #[test]
    fn a_built_tab_is_saved_from_its_panes() {
        let tab = Tab {
            id: 2,
            pinned: true,
            state: TabState::Built {
                tree: PaneTree::Split {
                    axis: SplitAxis::Vertical,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(10)),
                    second: Box::new(PaneTree::Split {
                        axis: SplitAxis::Vertical,
                        ratio: 0.5,
                        first: Box::new(PaneTree::Leaf(11)),
                        second: Box::new(PaneTree::Leaf(12)),
                    }),
                },
                focused: 12,
            },
        };
        let saved = saved_tab(&tab, |id| match id {
            10 => Some(pane(PaneKind::Agent, "/a")),
            11 => None,
            _ => Some(pane(PaneKind::Terminal, "/c")),
        })
        .unwrap();
        assert!(saved.pinned);
        assert_eq!(saved.layout.leaves().len(), 2);
        assert_eq!(saved.focused, 1);
    }

    /// Follow tabs are not saved: the active tab is counted among the saved
    /// ones, so a follow tab in front of it no longer brings another one
    /// back focused.
    /// A hot reload keeps the zterm mirror the dropped Workspace parked: the
    /// keep keys retained before the new one starts include it, or the
    /// mirror was gone by the time the new link looked for it.
    #[test]
    fn a_hot_reload_retains_the_parked_zterm_mirror() {
        let state: crate::features::workspaces::SavedState =
            serde_json::from_str("{}").expect("an empty saved state");
        assert!(kept_wanted(&state).contains(crate::features::zterm_link::KEEP));
        assert!(kept_wanted(&state).contains(crate::features::zterm_link::KEEP_SLOTS));
        assert!(kept_wanted(&state).contains(crate::features::zterm_link::KEEP_FRONT));
    }

    #[test]
    fn the_active_tab_counts_only_saved_tabs() {
        let built = |id: usize, pane: usize| Tab {
            id,
            pinned: false,
            state: TabState::Built {
                tree: PaneTree::Leaf(pane),
                focused: pane,
            },
        };
        // Tabs: follow (pane 1), terminal (2), follow (3), agent (4).
        let tabs = vec![built(1, 1), built(2, 2), built(3, 3), built(4, 4)];
        let saved_pane = |id: usize| match id {
            2 => Some(pane(PaneKind::Terminal, "/t")),
            4 => Some(pane(PaneKind::Agent, "/a")),
            _ => None,
        };
        let (saved, active) = saved_tabs(&tabs, 3, saved_pane);
        assert_eq!(saved.len(), 2);
        assert_eq!(active, 1);
        assert_eq!(saved_tabs(&tabs, 1, saved_pane).1, 0);
        // A follow tab active: the saved one before it.
        assert_eq!(saved_tabs(&tabs, 2, saved_pane).1, 0);
        assert_eq!(saved_tabs(&tabs, 0, saved_pane).1, 0);
    }
}

/// zanagsu: ends what a hot reload parked (terminals, agents) for panes not
/// in `state`; what a tab not built yet will take back stays parked.
#[cfg(feature = "hot")]
pub(crate) fn retain_kept(state: &SavedState) {
    let wanted = kept_wanted(state);
    gentle_keep::retain(|key| wanted.contains(key));
}

/// The keep keys a hot reload hands on: the saved panes' terminals and
/// sessions, and the zterm mirror.
fn kept_wanted(state: &SavedState) -> std::collections::HashSet<String> {
    let mut wanted = std::collections::HashSet::new();
    // zanagsu: the zterm mirror parked by the Workspace a hot reload drops:
    // the new one takes it back after this runs (zterm_link::Link::start).
    wanted.insert(crate::features::zterm_link::KEEP.to_string());
    // #90: and where its follow tabs were, parked apart.
    wanted.insert(crate::features::zterm_link::KEEP_SLOTS.to_string());
    // #90: and the follow tab that was in front (without it in this list
    // the parked front ended here and the reload came back on the shell).
    wanted.insert(crate::features::zterm_link::KEEP_FRONT.to_string());
    for tab in state.workspaces.iter().flat_map(|w| &w.tabs) {
        for pane in tab.layout.leaves() {
            wanted.extend(pane.keep.as_deref().map(gentle_keep::term::key));
            wanted.extend(
                pane.session
                    .as_deref()
                    .map(crate::features::session::keep_key),
            );
        }
    }
    wanted
}
