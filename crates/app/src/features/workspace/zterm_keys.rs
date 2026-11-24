//! zanagsu: zterm's keys (ZANAGSU.md). In every profile but `raw` the window
//! takes zterm's Alt layout to move between workspaces, tabs and panes, on
//! top of upstream's own keys. Moving between workspaces this way puts the
//! sidebar back to following the shown one. Off macOS only: there Alt types
//! symbols.
//!
//! | zterm | here |
//! | --- | --- |
//! | Alt+U I O J K L M , . | workspace 1..9 |
//! | Alt+D / Alt+E | next / previous workspace |
//! | Alt+Shift+D / Alt+Shift+E | move the workspace down / up |
//! | Alt+C, Ctrl+Shift+N | new workspace in the current folder |
//! | Alt+W | delete the workspace (no prompt, like zterm) |
//! | Alt+1..9 | tab 1..9 |
//! | Alt+F / Alt+S, Ctrl+PgDn / Ctrl+PgUp | next / previous tab |
//! | Alt+Shift+F / Alt+Shift+S | move the tab right / left |
//! | Alt+Shift+W | close the tab |
//! | Alt+V / Alt+Shift+V | split right / down |
//! | Alt+X, Ctrl+Shift+X | close the pane |
//! | Alt+Shift+L K / Alt+Shift+J I | next / previous pane |
//! | Ctrl+Shift+B | sidebar |
//! | Ctrl+Shift+P | palette |

use super::*;
use crate::features::app_profile;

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
        MoveSpaceUp,
        MoveSpaceDown,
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
        KeyBinding::new("alt-d", NextSpace, None),
        KeyBinding::new("alt-e", PrevSpace, None),
        KeyBinding::new("alt-shift-d", MoveSpaceDown, None),
        KeyBinding::new("alt-shift-e", MoveSpaceUp, None),
        KeyBinding::new("alt-c", NewSpace, None),
        KeyBinding::new("ctrl-shift-n", NewSpace, None),
        KeyBinding::new("alt-w", CloseSpace, None),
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
            (Space1, 0, follow_workspace),
            (Space2, 1, follow_workspace),
            (Space3, 2, follow_workspace),
            (Space4, 3, follow_workspace),
            (Space5, 4, follow_workspace),
            (Space6, 5, follow_workspace),
            (Space7, 6, follow_workspace),
            (Space8, 7, follow_workspace),
            (Space9, 8, follow_workspace),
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
            cx.listener(|this, _: &NextSpace, window, cx| this.cycle_workspace(1, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &PrevSpace, window, cx| this.cycle_workspace(-1, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &MoveSpaceDown, window, cx| this.shift_workspace(1, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &MoveSpaceUp, window, cx| this.shift_workspace(-1, window, cx)),
        )
        .on_action(cx.listener(|this, _: &NewSpace, window, cx| {
            let cwd = this.active_cwd(cx);
            this.create_workspace(None, cwd, window, cx)
        }))
        .on_action(cx.listener(|this, _: &CloseSpace, window, cx| {
            let current = this.current;
            this.confirm_delete_workspace(current, window, cx)
        }))
        .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.shift_tab(1, cx)))
        .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.shift_tab(-1, cx)))
    }

    /// Workspace `index`, with the sidebar following: groups opened or closed
    /// by hand go back to "only the shown one open", like zterm's sidebar.
    pub(super) fn follow_workspace(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.spaces.len() {
            self.sidebar_open_spaces.clear();
            self.switch_workspace(index, window, cx);
        }
    }

    /// Tab `index` of the shown workspace, when it has one.
    fn goto_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.space().tabs.len() {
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
        let to = self.current as isize + step;
        if to >= 0 && (to as usize) < self.spaces.len() {
            self.move_workspace(self.current, to as usize, window, cx);
        }
    }

    /// Move the active tab one place right (`1`) or left (`-1`).
    fn shift_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let space = self.space();
        let to = space.active as isize + step;
        if let Some(tab) = space.tabs.get(space.active)
            && to >= 0
        {
            let id = tab.id;
            self.move_tab(id, to as usize, cx);
        }
    }
}
