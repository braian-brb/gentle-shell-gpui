//! zanagsu: the workspace's side of app profiles (ZANAGSU.md): the profile's
//! startup tab, Claude Code tabs, and the title bar chip that switches the
//! app to another profile.

use super::view::TITLE_ITEM;
use super::*;
use crate::features::app_profile::{self, NewClaudeTab, StartupTab};

impl Workspace {
    /// The tab a workspace with none gets: the active profile's choice.
    pub(super) fn open_startup_tab(
        &mut self,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match app_profile::active().startup_tab {
            StartupTab::Agent => self.open_tab(PaneKind::Agent, root, None, None, window, cx),
            StartupTab::Terminal => self.open_tab(PaneKind::Terminal, root, None, None, window, cx),
            StartupTab::Claude => self.open_claude_tab(root, window, cx),
        }
    }

    /// A terminal tab in `cwd` that runs `claude` once its shell is ready;
    /// quitting Claude Code leaves the shell.
    pub(super) fn open_claude_tab(
        &mut self,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.new_pane(PaneKind::Terminal, cwd, None, None, window, cx) else {
            return;
        };
        self.push_pane_tab(pane, window, cx);
        let terminal = self.panes.get(&pane).and_then(|p| {
            p.item
                .view
                .clone()
                .downcast::<crate::features::terminal::TerminalView>()
                .ok()
        });
        if let Some(terminal) = terminal {
            terminal.update(cx, |terminal, cx| {
                terminal.type_when_ready("claude\r".into(), cx)
            });
        }
    }

    pub(super) fn on_new_claude_tab(
        &mut self,
        _: &NewClaudeTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.active_cwd(cx);
        self.open_claude_tab(cwd, window, cx);
    }

    /// Reopen the app in profile `name`; this window quits once the new one
    /// is on its way (workspaces are saved on quit).
    pub(super) fn switch_app_profile(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match app_profile::switch(name) {
            Ok(()) => cx.quit(),
            Err(error) => window.push_notification(
                Notification::error(format!("Couldn't open the {name} profile: {error}")),
                cx,
            ),
        }
    }

    /// The active app profile, small, after the workspace chip; a click
    /// lists the other profiles.
    pub(super) fn render_app_profile_chip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("app-profile-chip")
            .flex_none()
            .h(rems(TITLE_ITEM / 16.))
            .px(rems(6. / 16.))
            .rounded(rems(8. / 16.))
            .text_size(rems(11. / 16.))
            .text_color(ui::muted())
            .cursor_pointer()
            .hover(|s| s.bg(ui::popover_bg().opacity(0.8)))
            .when(!self.popups_open(), |chip| {
                chip.tooltip(|window, cx| Tooltip::new("App profile · switch").build(window, cx))
            })
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_app_profile_menu(event.position, window, cx);
                }),
            )
            .child(app_profile::active().name)
    }

    fn open_app_profile_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let active = app_profile::active().name;
        let others: Vec<String> = app_profile::available()
            .into_iter()
            .filter(|name| *name != active)
            .collect();
        self.open_owned_menu(
            "app-profile-menu",
            position,
            move |mut menu, _, _cx| {
                for name in others {
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("Switch to {name}"))
                            .icon(Icon::new(IconName::RefreshCw))
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.switch_app_profile(&name, window, cx)
                                });
                            }),
                    );
                }
                menu
            },
            window,
            cx,
        );
    }
}

/// The + menu's Claude Code row, after the terminal's.
pub(super) fn claude_menu_item(weak: WeakEntity<Workspace>) -> PopupMenuItem {
    let keys = if cfg!(target_os = "macos") {
        "⌥⌘C"
    } else {
        "Ctrl+Alt+C"
    };
    PopupMenuItem::element(move |_, _| {
        super::view::menu_row(
            IconName::SquareTerminal,
            "Claude Code tab",
            "claude in this folder",
            keys,
        )
    })
    .on_click(move |_, window, cx| {
        let _ = weak.update(cx, |this, cx| {
            this.on_new_claude_tab(&NewClaudeTab, window, cx)
        });
    })
}

impl Workspace {
    /// Ctrl+C on a quiet agent with an empty composer and nothing selected
    /// (any profile but raw): focus the tab's terminal, or split the agent's
    /// pane with one in its folder (⌘D's split). Otherwise Ctrl+C goes on
    /// as usual. ⌘] / ⌘[ come back.
    pub(super) fn on_agent_ctrl_c(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys = &event.keystroke;
        let m = &keys.modifiers;
        if keys.key != "c" || !m.control || m.alt || m.shift || m.platform {
            return;
        }
        if app_profile::active().name == app_profile::RAW {
            return;
        }
        let Some(tab) = self.tab() else {
            return;
        };
        let Some(agent) = tab.focused().and_then(|id| self.panes.get(&id)) else {
            return;
        };
        let Some(session) = agent.session.clone() else {
            return;
        };
        // The keyboard is in the agent, not an overlay or a side panel.
        if !agent.item.focus.contains_focused(window, cx) {
            return;
        }
        let cwd = self.pane_cwd(agent, cx);
        let terminal = tab.leaves().into_iter().find(|id| {
            self.panes
                .get(id)
                .is_some_and(|p| p.item.kind == PaneKind::Terminal)
        });
        if gpui_kit::base::TextSelection::has_selection(window, cx)
            || !session.read(cx).quiet_and_empty(cx)
        {
            return;
        }
        cx.stop_propagation();
        match terminal {
            Some(id) => self.focus_pane(id, window, cx),
            None => self.tile(Some((PaneKind::Terminal, cwd)), window, cx),
        }
    }
}
