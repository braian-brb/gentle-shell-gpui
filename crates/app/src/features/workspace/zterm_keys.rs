//! zanagsu: zterm's keys (ZANAGSU.md). In every profile but `raw` the window
//! takes zterm's Alt layout to move between workspaces, tabs and panes, on
//! top of upstream's own keys. Moving between workspaces this way puts the
//! sidebar back to following the shown one. Off macOS only: there Alt types
//! symbols.
//!
//! | zterm | here |
//! | --- | --- |
//! | Alt+U I O J K L M , . | workspace 1..9 (zterm's space 1..9 in rail order when the sidebar mirrors zterm: the marked chip moves) |
//! | Alt+D / Alt+E | next / previous agent in the rail, across workspaces (next / previous chip when mirroring zterm) |
//! | Alt+Shift+D / Alt+Shift+E | move the workspace down / up (zterm's shown space when mirroring zterm) |
//! | Alt+A | the other kind fills the tab (terminal ↔ agent), the other one hidden; only this workspace's panes, an agent in the shell's live folder (else a new one: `alt_a_agent`, zanagsu = Claude Code, Opus 5.5, medium) |
//! | Alt+C, Ctrl+Shift+N | new workspace in the current folder, with a terminal |
//! | Alt+W, Alt+Q, Alt+Shift+X | delete the workspace (no prompt, like zterm); mirroring zterm: close zterm's shown space and show the next one |
//! | Alt+1..9 | tab 1..9 (zterm's tabs of the shown space when mirroring; Alt+F/S too) |
//! | Alt+F / Alt+S, Ctrl+PgDn / Ctrl+PgUp | next / previous tab |
//! | Alt+Shift+F / Alt+Shift+S | move the tab right / left |
//! | Alt+Shift+W | close the tab (a zterm pane's tab closes in zterm) |
//! | Alt+V / Alt+Shift+V | split right / down |
//! | Alt+X, Ctrl+Shift+X | close the pane (a zterm pane closes in zterm) |
//! | Alt+Shift+L K / Alt+Shift+J I | next / previous pane |
//! | Ctrl+Shift+B | sidebar |
//! | Ctrl+Shift+P | palette |
//!
//! With the focus in a terminal, Alt+D/W/V/F/S go to the shell (readline): see [`SHELL_KEYS`].

use std::path::{Path, PathBuf};

use super::*;
use crate::features::app_profile;
use crate::features::terminal::TerminalView;

actions!(
    zanagsu,
    [
        Space1,
        Space2,
        Space3,
        Space4,
        Space5,
        Space6,
        Space7,
        Space8,
        Space9,
        NextSpace,
        PrevSpace,
        NextAgent,
        PrevAgent,
        SwapAgentTerminal,
        MoveSpaceUp,
        MoveSpaceDown,
        RenameSpace,
        RenameTab,
        NewSpace,
        CloseSpace,
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        Tab5,
        Tab6,
        Tab7,
        Tab8,
        Tab9,
        MoveTabLeft,
        MoveTabRight
    ]
);

/// zterm's layout is on: every profile but `raw`, off macOS.
pub fn on() -> bool {
    !cfg!(target_os = "macos") && app_profile::active().name != app_profile::RAW
}

pub fn bind_keys(cx: &mut App) {
    if !on() {
        return;
    }
    cx.bind_keys([
        KeyBinding::new("alt-u", Space1, None),
        KeyBinding::new("alt-i", Space2, None),
        KeyBinding::new("alt-o", Space3, None),
        KeyBinding::new("alt-j", Space4, None),
        KeyBinding::new("alt-k", Space5, None),
        KeyBinding::new("alt-l", Space6, None),
        KeyBinding::new("alt-m", Space7, None),
        KeyBinding::new("alt-,", Space8, None),
        KeyBinding::new("alt-.", Space9, None),
        KeyBinding::new("alt-1", Tab1, None),
        KeyBinding::new("alt-2", Tab2, None),
        KeyBinding::new("alt-3", Tab3, None),
        KeyBinding::new("alt-4", Tab4, None),
        KeyBinding::new("alt-5", Tab5, None),
        KeyBinding::new("alt-6", Tab6, None),
        KeyBinding::new("alt-7", Tab7, None),
        KeyBinding::new("alt-8", Tab8, None),
        KeyBinding::new("alt-9", Tab9, None),
        KeyBinding::new("alt-a", SwapAgentTerminal, None),
        KeyBinding::new("alt-d", NextAgent, None),
        KeyBinding::new("alt-e", PrevAgent, None),
        KeyBinding::new("alt-shift-d", MoveSpaceDown, None),
        KeyBinding::new("alt-shift-e", MoveSpaceUp, None),
        KeyBinding::new("alt-c", NewSpace, None),
        // zanagsu: zterm's «Renombrar espacio / pestaña» (its prefix+shift+n/r).
        KeyBinding::new("alt-shift-n", RenameSpace, None),
        KeyBinding::new("alt-shift-r", RenameTab, None),
        KeyBinding::new("ctrl-shift-n", NewSpace, None),
        KeyBinding::new("alt-w", CloseSpace, None),
        KeyBinding::new("alt-q", CloseSpace, None),
        KeyBinding::new("alt-shift-x", CloseSpace, None),
        KeyBinding::new("alt-f", NextTab, None),
        KeyBinding::new("alt-s", PrevTab, None),
        KeyBinding::new("ctrl-pagedown", NextTab, None),
        KeyBinding::new("ctrl-pageup", PrevTab, None),
        KeyBinding::new("alt-shift-f", MoveTabRight, None),
        KeyBinding::new("alt-shift-s", MoveTabLeft, None),
        KeyBinding::new("alt-shift-w", CloseTab, None),
        KeyBinding::new("alt-v", SplitRight, None),
        KeyBinding::new("alt-shift-v", SplitDown, None),
        KeyBinding::new("alt-x", ClosePane, None),
        KeyBinding::new("ctrl-shift-x", ClosePane, None),
        KeyBinding::new("alt-shift-l", FocusNextPane, None),
        KeyBinding::new("alt-shift-k", FocusNextPane, None),
        KeyBinding::new("alt-shift-j", FocusPrevPane, None),
        KeyBinding::new("alt-shift-i", FocusPrevPane, None),
        KeyBinding::new("ctrl-shift-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-shift-p", OpenPalette, None),
    ]);
    cx.bind_keys(shell_keys());
}

/// Alt+D/W/V/F/S are readline's (kill word, kill word back, …, forward word)
/// in a terminal: there they go to the shell, a deeper context than the
/// window's bindings above, and stay the desktop's everywhere else (the
/// chat included). From a terminal their actions keep other keys: Alt+E /
/// Ctrl+Shift+PgDn (agents), Alt+Q / Alt+Shift+X (close), Ctrl+PgDn / PgUp
/// (tabs), the leader + V or the menu (split right).
pub(crate) const SHELL_KEYS: [&str; 5] = ["alt-d", "alt-w", "alt-v", "alt-f", "alt-s"];

fn shell_keys() -> Vec<KeyBinding> {
    use crate::features::terminal::{KEY_CONTEXT, SendKeystroke};
    SHELL_KEYS
        .iter()
        .map(|key| {
            let ks = gpui_kit::Keystroke::parse(key).expect("valid keystroke");
            KeyBinding::new(key, SendKeystroke(ks), Some(KEY_CONTEXT))
        })
        .collect()
}

impl Workspace {
    /// The window's listeners for the actions above.
    pub(super) fn zterm_key_listeners(&self, root: Div, cx: &mut Context<Self>) -> Div {
        macro_rules! goto {
            ($root:expr, $(($action:ident, $index:expr, $method:ident)),*) => {
                $root$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.$method($index, window, cx)
                })))*
            };
        }
        let root = goto!(
            root,
            (Space1, 0, goto_space),
            (Space2, 1, goto_space),
            (Space3, 2, goto_space),
            (Space4, 3, goto_space),
            (Space5, 4, goto_space),
            (Space6, 5, goto_space),
            (Space7, 6, goto_space),
            (Space8, 7, goto_space),
            (Space9, 8, goto_space),
            (Tab1, 0, goto_tab),
            (Tab2, 1, goto_tab),
            (Tab3, 2, goto_tab),
            (Tab4, 3, goto_tab),
            (Tab5, 4, goto_tab),
            (Tab6, 5, goto_tab),
            (Tab7, 6, goto_tab),
            (Tab8, 7, goto_tab),
            (Tab9, 8, goto_tab)
        );
        root.on_action(
            cx.listener(|this, _: &NextSpace, window, cx| this.step_space(1, window, cx)),
        )
        .on_action(cx.listener(|this, _: &PrevSpace, window, cx| this.step_space(-1, window, cx)))
        .on_action(cx.listener(|this, _: &SwapAgentTerminal, window, cx| {
            this.swap_agent_terminal(window, cx)
        }))
        .on_action(cx.listener(|this, _: &NextAgent, window, cx| this.alt_agent(1, window, cx)))
        .on_action(cx.listener(|this, _: &PrevAgent, window, cx| this.alt_agent(-1, window, cx)))
        .on_action(
            cx.listener(|this, _: &MoveSpaceDown, window, cx| this.shift_workspace(1, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &MoveSpaceUp, window, cx| this.shift_workspace(-1, window, cx)),
        )
        .on_action(cx.listener(|this, _: &RenameSpace, window, cx| {
            this.zterm_start_rename(false, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &RenameTab, window, cx| {
                this.zterm_start_rename(true, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &NewSpace, window, cx| {
            // The sidebar shows zterm's spaces: the space is made there (a
            // desktop workspace would not show), in the focused shell's folder.
            if this.zterm_mirror() {
                let cwd = this
                    .focused_pane()
                    .and_then(|id| this.panes.get(&id))
                    .map(|pane| this.live_cwd(pane, cx))
                    .unwrap_or_else(|| this.active_cwd(cx));
                this.zterm_new_space_in(&cwd);
                cx.notify();
                return;
            }
            // zterm's way: the new workspace opens with a terminal in it.
            let cwd = this.active_cwd(cx);
            this.create_workspace(None, cwd, window, cx);
            let index = this.current;
            this.open_workspace_tab(index, PaneKind::Terminal, window, cx)
        }))
        .on_action(cx.listener(|this, _: &CloseSpace, window, cx| {
            // Mirroring zterm: zterm's space closes, the next one shows.
            if this.zterm_close_space(window, cx) {
                return;
            }
            let current = this.current;
            this.confirm_delete_workspace(current, window, cx)
        }))
        .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.shift_tab(1, cx)))
        .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.shift_tab(-1, cx)))
    }

    /// Alt+U..Alt+.: space `index`. With the sidebar mirroring zterm, the
    /// rail draws zterm's spaces, so the key goes to zterm's space `index`
    /// in rail order (like a click on its chip, the marked one moves with
    /// it); else to the desktop's own workspace.
    fn goto_space(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // zanagsu: the person moves: what shows next goes to zterm too.
        self.zterm_link.user_moved();
        if self.zterm_mirror() {
            return self.zterm_goto_space(index, window, cx);
        }
        self.follow_workspace(index, window, cx)
    }

    /// The next / previous space, zterm's when the sidebar mirrors it.
    fn step_space(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        // zanagsu: the person moves: what shows next goes to zterm too.
        self.zterm_link.user_moved();
        if self.zterm_mirror() {
            return self.zterm_step_space(step, window, cx);
        }
        self.cycle_workspace(step, window, cx)
    }

    /// Alt+D / Alt+E: the next / previous agent; with the sidebar mirroring
    /// zterm the rail has one chip per space, so the next / previous chip.
    fn alt_agent(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        // zanagsu: the person moves: what shows next goes to zterm too.
        self.zterm_link.user_moved();
        if self.zterm_mirror() {
            return self.zterm_step_space(step, window, cx);
        }
        self.cycle_agent(step, window, cx)
    }

    /// Workspace `index` (upstream's sidebar shows them all, nothing to fold).
    pub(super) fn follow_workspace(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index < self.spaces.len() {
            self.switch_workspace(index, window, cx);
        }
    }

    /// Tab `index` of the shown workspace, when it has one.
    fn goto_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // zanagsu: the person moves: what shows next goes to zterm too.
        self.zterm_link.user_moved();
        if self.zterm_goto_tab(index, window, cx) {
            return;
        }
        if index < self.space().map_or(0, |s| s.tabs.len()) {
            self.activate(index, window, cx);
        }
    }

    /// The next (`1`) or previous (`-1`) workspace, wrapping around.
    fn cycle_workspace(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.spaces.len() as isize;
        if len > 1 {
            let index = (self.current as isize + step).rem_euclid(len) as usize;
            self.follow_workspace(index, window, cx);
        }
    }

    /// Move the shown workspace one row down (`1`) or up (`-1`).
    fn shift_workspace(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        // The rail shows zterm's spaces: the shown one moves there.
        if self.zterm_mirror() {
            if let Some(space) = self.zterm_link.current_space() {
                self.zterm_link.move_space(space, step as i64);
                self.zterm_link.refresh_now();
                cx.notify();
            }
            return;
        }
        let to = self.current as isize + step;
        if to >= 0 && (to as usize) < self.spaces.len() {
            self.move_workspace(self.current, to as usize, window, cx);
        }
    }

    /// Move the active tab one place right (`1`) or left (`-1`).
    fn shift_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(space) = self.space() else {
            return;
        };
        let to = space.active as isize + step;
        if let Some(tab) = space.tabs.get(space.active)
            && to >= 0
        {
            let id = tab.id;
            self.move_tab(id, to as usize, cx);
        }
    }

    /// The rail's stops, top to bottom, like the compact sidebar lists them:
    /// an open workspace gives each tab (each pane of a split tab), a
    /// folded or empty one just itself. `(space, tab, leaf)`.
    fn agent_stops(&self) -> Vec<(usize, Option<usize>, Option<usize>)> {
        let mut stops = Vec::new();
        for (s, space) in self.spaces.iter().enumerate() {
            if space.tabs.is_empty() || !self.sidebar_space_open(s) {
                stops.push((s, None, None));
                continue;
            }
            for (t, tab) in space.tabs.iter().enumerate() {
                let leaves = match &tab.state {
                    TabState::Built { tree, .. } => tree.leaves().len(),
                    TabState::Unbuilt(saved) => saved.layout.len(),
                };
                if leaves > 1 {
                    stops.extend((0..leaves).map(|l| (s, Some(t), Some(l))));
                } else {
                    stops.push((s, Some(t), None));
                }
            }
        }
        stops
    }

    /// The stop on screen: the shown workspace, its active tab, its focused pane.
    fn agent_stop_now(&self) -> (usize, Option<usize>, Option<usize>) {
        let s = self.current;
        let Some(space) = self.spaces.get(s) else {
            return (s, None, None);
        };
        if space.tabs.is_empty() || !self.sidebar_space_open(s) {
            return (s, None, None);
        }
        let t = space.active;
        let leaf = space.tabs.get(t).and_then(|tab| match &tab.state {
            TabState::Built { tree, focused, .. } => {
                let leaves = tree.leaves();
                (leaves.len() > 1)
                    .then(|| leaves.iter().position(|p| p == focused))
                    .flatten()
            }
            TabState::Unbuilt(saved) => (saved.layout.len() > 1).then_some(saved.focused),
        });
        (s, Some(t), leaf)
    }

    /// The next (`1`) or previous (`-1`) agent in the rail, wrapping around
    /// and crossing workspaces.
    fn cycle_agent(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.agent_stops();
        if stops.len() < 2 {
            return;
        }
        let now = self.agent_stop_now();
        let at = stops.iter().position(|stop| *stop == now).unwrap_or(0);
        let len = stops.len() as isize;
        let (s, tab, leaf) = stops[(at as isize + step).rem_euclid(len) as usize];
        let Some(t) = tab else {
            return self.follow_workspace(s, window, cx);
        };
        // A built pane: reveal it (switches workspace and tab as needed).
        let pane = match &self.spaces[s].tabs[t].state {
            TabState::Built { tree, focused, .. } => match leaf {
                Some(l) => tree.leaves().get(l).copied(),
                None => Some(*focused),
            },
            TabState::Unbuilt(_) => None,
        };
        if let Some(pane) = pane {
            return self.reveal_pane(pane, window, cx);
        }
        if let (Some(l), TabState::Unbuilt(saved)) = (leaf, &mut self.spaces[s].tabs[t].state) {
            saved.focused = l;
        }
        if s == self.current {
            self.activate(t, window, cx);
        } else {
            self.spaces[s].active = t;
            self.switch_workspace(s, window, cx);
        }
    }

    /// Alt+A: from a terminal to an agent, from an agent to a terminal, and
    /// only that one fills the tab (zterm's fill, not a half split): the
    /// other pane stays open and alive behind it. Only this workspace counts
    /// ([`alt_a_pick`]): from a terminal, an agent in the folder its shell is
    /// in now (after `cd`/`z`), else a new one there, running the profile's
    /// `alt_a_agent` (zanagsu: Claude Code, Opus 5.5, medium effort); from an
    /// agent, a terminal in its folder, else any terminal, else a new one.
    fn swap_agent_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // zanagsu: the person moves: what shows next goes to zterm too.
        self.zterm_link.user_moved();
        // Mirroring zterm: the agent or shell is found or made there, so
        // zterm shows it too (a desktop-only agent would not be in zterm).
        if self.zterm_mirror() {
            let focused = self.focused_pane().and_then(|id| self.panes.get(&id));
            let kind = focused.map(|pane| pane.item.kind);
            let cwd = focused
                .map(|pane| self.live_cwd(pane, cx))
                .unwrap_or_else(|| self.root());
            if self.zterm_swap_agent_terminal(kind, cwd, window, cx) {
                return;
            }
        }
        let Some(space) = self.space() else {
            return;
        };
        // What fills the tab now: the pane Alt+A filled it with while it is
        // still in the shown tab (`zoom` is one for the window, it may be a
        // pane of another workspace), else the focused one.
        let shown = self.tab().and_then(|t| t.built_tree()).map(|t| t.leaves());
        let front = self
            .zoom
            .filter(|id| shown.as_ref().is_some_and(|l| l.contains(id)))
            .or_else(|| self.focused_pane())
            .filter(|id| self.panes.contains_key(id));
        let Some((kind, cwd)) = front.and_then(|id| {
            let pane = self.panes.get(&id)?;
            Some((pane.item.kind, self.live_cwd(pane, cx)))
        }) else {
            return;
        };
        let want = if kind == PaneKind::Agent {
            PaneKind::Terminal
        } else {
            PaneKind::Agent
        };
        // Alt+A opens Claude direct: a plain Pi agent (one restored after a
        // restart, the layout keeps no agent type) is not one to go back to.
        let direct_only = app_profile::active().alt_a.agent().is_some();
        // This workspace's panes, this tab first, then the others in order.
        let order = std::iter::once(space.active)
            .chain((0..space.tabs.len()).filter(|t| *t != space.active));
        let candidates: Vec<(PaneId, PaneKind, PathBuf)> = order
            .filter_map(|t| match &space.tabs[t].state {
                TabState::Built { tree, .. } => Some(tree.leaves()),
                TabState::Unbuilt(_) => None,
            })
            .flatten()
            .filter_map(|id| {
                let pane = self.panes.get(&id)?;
                if direct_only
                    && pane.item.kind == PaneKind::Agent
                    && !pane
                        .session
                        .as_ref()
                        .is_some_and(|s| s.read(cx).is_claude_direct())
                {
                    return None;
                }
                Some((id, pane.item.kind, same_dir(&self.live_cwd(pane, cx))))
            })
            .collect();
        match alt_a_pick(want, &same_dir(&cwd), &candidates) {
            Some(pane) => self.reveal_pane(pane, window, cx),
            None => {
                if want == PaneKind::Agent {
                    self.next_agent = app_profile::active().alt_a.agent();
                }
                self.tile(Some((want, cwd)), window, cx);
                // Consumed by the new agent; nothing else may inherit it.
                self.next_agent = None;
            }
        }
        // The one we went to, alone on screen.
        self.zoom = self.focused_pane();
        cx.notify();
    }

    /// The folder a pane works in now: a terminal's shell after its `cd`s
    /// (from `/proc`), else the folder it opened in; an agent's own.
    pub(super) fn live_cwd(&self, pane: &Pane, cx: &App) -> PathBuf {
        // A terminal attached to a zterm pane: its shell is zterm's, whose
        // folder zterm reports (the attach client's own never moves).
        let attached = self.zterm_link.terminals.iter().find_map(|(number, id)| {
            self.panes
                .get(id)
                .is_some_and(|p| std::ptr::eq(p, pane))
                .then_some(*number)
        });
        if let Some(number) = attached
            && let Some(row) = self.zterm_link.rows().iter().find(|r| r.id == number)
            && Path::new(&row.cwd).is_dir()
        {
            return PathBuf::from(&row.cwd);
        }
        pane.item
            .view
            .clone()
            .downcast::<TerminalView>()
            .ok()
            .and_then(|terminal| terminal.read(cx).live_cwd())
            .unwrap_or_else(|| self.pane_cwd(pane, cx))
    }
}

/// `dir` as `/proc` spells it (symlinks resolved), so a shell's folder and an
/// agent's compare equal; as given when it can't be resolved.
pub(super) fn same_dir(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// Where Alt+A goes among one workspace's `panes` (id, kind, folder; the
/// shown tab's first): to an agent only in `cwd`, to a terminal in `cwd`
/// first and else the first terminal. `None`: open a new one.
fn alt_a_pick<Id: Copy>(
    want: PaneKind,
    cwd: &Path,
    panes: &[(Id, PaneKind, PathBuf)],
) -> Option<Id> {
    let of_kind = || panes.iter().filter(|(_, kind, _)| *kind == want);
    of_kind()
        .find(|(_, _, dir)| dir == cwd)
        .or_else(|| {
            (want == PaneKind::Terminal)
                .then(|| of_kind().next())
                .flatten()
        })
        .map(|(id, ..)| *id)
}

#[cfg(test)]
mod alt_a_tests {
    use super::{PaneKind, alt_a_pick};
    use std::path::{Path, PathBuf};

    fn panes() -> Vec<(u32, PaneKind, PathBuf)> {
        vec![
            (1, PaneKind::Terminal, "/home/u".into()),
            (2, PaneKind::Agent, "/home/u".into()),
            (3, PaneKind::Terminal, "/home/u/zanagsu".into()),
            (4, PaneKind::Agent, "/home/u/dots".into()),
        ]
    }

    #[test]
    fn from_a_terminal_only_an_agent_in_its_folder() {
        let panes = panes();
        let pick = |dir: &str| alt_a_pick(PaneKind::Agent, Path::new(dir), &panes);
        assert_eq!(pick("/home/u/dots"), Some(4));
        assert_eq!(pick("/home/u"), Some(2));
        // `z zanagsu`: no agent there yet, a new one opens.
        assert_eq!(pick("/home/u/zanagsu"), None);
    }

    #[test]
    fn from_an_agent_a_terminal_in_its_folder_else_the_first() {
        let panes = panes();
        let pick = |dir: &str| alt_a_pick(PaneKind::Terminal, Path::new(dir), &panes);
        assert_eq!(pick("/home/u/zanagsu"), Some(3));
        assert_eq!(pick("/home/u/dots"), Some(1));
        let agents: Vec<_> = panes
            .into_iter()
            .filter(|p| p.1 == PaneKind::Agent)
            .collect();
        assert_eq!(
            alt_a_pick(PaneKind::Terminal, Path::new("/x"), &agents),
            None
        );
    }
}

#[cfg(test)]
mod shell_keys_tests {
    use super::{NextAgent, SHELL_KEYS, shell_keys};
    use gpui::{Action as _, KeyBinding, KeyContext, Keystroke, TestAppContext};

    /// Punto 85: in a terminal Alt+D/W/V/F/S reach the shell; anywhere else
    /// (the chat) the window's binding still runs.
    #[gpui::test]
    fn alt_readline_keys_go_to_the_shell_only_in_a_terminal(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            cx.bind_keys(SHELL_KEYS.map(|k| KeyBinding::new(k, NextAgent, None)));
            cx.bind_keys(shell_keys());
        });
        fn first(cx: &mut TestAppContext, contexts: &[&str], key: &'static str) -> Option<String> {
            let contexts: Vec<_> = contexts
                .iter()
                .map(|c| KeyContext::parse(c).unwrap())
                .collect();
            cx.update(|cx| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts)
                    .0
                    .first()
                    .map(|b| b.action().name().to_string())
            })
        }
        for key in SHELL_KEYS {
            assert_eq!(
                first(cx, &["GentleWorkspace", "Terminal"], key).as_deref(),
                Some("terminal::SendKeystroke"),
                "{key} in a terminal"
            );
            assert_eq!(
                first(cx, &["GentleWorkspace", "Chat"], key).as_deref(),
                Some(NextAgent.name()),
                "{key} outside a terminal"
            );
        }
    }
}
