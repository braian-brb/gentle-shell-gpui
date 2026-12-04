//! The permission mode chip and its picker.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::shared::ui;
use gentle_core::gentle_state::PermissionMode;

impl SessionView {
    pub(crate) fn open_permission_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_model_picker(false, window, cx);
        self.live.effort_picker = false;
        self.live.review_picker = false;
        self.usage.context_details_open = false;
        self.usage.session_details_expanded = false;
        self.live.permission_picker = true;
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(super) fn render_mode_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The chip is this session's mode. Picking one switches it now over
        // Desktop RPC; on a Shell without it the backend restarts on the same
        // conversation, mid-turn once the turn ends, and the chip shows both
        // until then.
        // zanagsu: a backend that declares its modes (a followed Claude Code
        // pane) gets exactly those, in its order, by Claude Code's names;
        // Pi gets its four.
        let declared: Vec<PermissionMode> = self
            .desktop
            .capabilities()
            .map(|caps| {
                caps.permission_modes
                    .iter()
                    .copied()
                    .map(crate::features::session::from_desktop_mode)
                    .collect()
            })
            .unwrap_or_default();
        let claude = !declared.is_empty();
        let modes: std::rc::Rc<Vec<PermissionMode>> = std::rc::Rc::new(if claude {
            declared
        } else {
            PermissionMode::ALL.to_vec()
        });
        let name = move |mode: PermissionMode| {
            if claude {
                mode.claude_label()
            } else {
                mode.label()
            }
        };
        let current = self.mode;
        // zanagsu: on a Claude Code tab `default_mode` is settings.json's
        // defaultMode and picking a mode never changes it, so nothing is
        // pending and the check and cursor follow the live mode.
        let default = if claude {
            current
        } else {
            self.default_mode.or(current)
        };
        let pending = default.filter(|d| current.is_some_and(|c| c != *d));
        let (icon, color) = mode_style(current);
        let weak = cx.entity().downgrade();
        let label = match (current, pending) {
            (Some(live), Some(next)) => format!("{} → {}", name(live), name(next)),
            (Some(live), None) => name(live).to_string(),
            (None, _) => "Permissions".to_string(),
        };
        let tooltip = match (current, pending) {
            (Some(_), Some(next)) => {
                format!(
                    "{label} · switches to {} when the current turn ends",
                    name(next)
                )
            }
            _ => format!("Permission mode: {label}"),
        };
        // Every mode is its icon alone, in its color: Normal quiet, the
        // riskier ones in their warning tones; the name is in the tooltip.
        let trigger = Button::new("mode-picker")
            .ghost()
            .xsmall()
            .rounded(px(999.))
            .icon(Icon::new(icon))
            .text_color(if current == Some(PermissionMode::Normal) {
                ui::faint()
            } else {
                color
            })
            .tooltip(tooltip);
        let toggle = weak.clone();
        Popover::new("mode-popover")
            .anchor(Anchor::BottomRight)
            .trigger(trigger)
            .open(self.live.permission_picker)
            .on_open_change(move |open, _, cx| {
                let _ = toggle.update(cx, |this, cx| {
                    this.live.permission_picker = *open;
                    if !*open {
                        this.live.escape_closed = Some(std::time::Instant::now());
                    }
                    cx.notify();
                });
            })
            .w(rems(340. / 16.))
            .appearance(false)
            .content(move |_, window, cx| {
                // ↑/↓ from the mode in force, Enter picks it, as a click.
                let start = modes
                    .iter()
                    .position(|mode| default == Some(*mode))
                    .unwrap_or(0);
                let keys = ui::PopoverKeys::new("mode-keys", start, window, cx);
                let cursor = keys.cursor(cx);
                let rows = modes
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(i, mode)| {
                        let (icon, color) = mode_style(Some(mode));
                        let weak = weak.clone();
                        let is_current = default == Some(mode);
                        h_flex()
                            .id(("mode", i))
                            .relative()
                            .w_full()
                            .gap_3()
                            .px_2()
                            .py_2()
                            .rounded(rems(ui::ISLAND_ROW / 16.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui::surface_hover()))
                            .when(i == cursor, |this| this.bg(ui::surface_hover()))
                            .child(
                                div()
                                    .size(rems(28. / 16.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_lg()
                                    .bg(color.opacity(0.12))
                                    .child(Icon::new(icon).small().text_color(color)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(rems(13. / 16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ui::fg())
                                            .child(name(mode)),
                                    )
                                    .child(
                                        div()
                                            .text_size(rems(12. / 16.))
                                            .text_color(ui::muted())
                                            .child(if claude {
                                                mode.claude_description()
                                            } else {
                                                mode.description()
                                            }),
                                    ),
                            )
                            .when(is_current, |this| {
                                this.child(
                                    Icon::new(IconName::Check).small().text_color(ui::accent()),
                                )
                            })
                            .on_click(cx.listener(
                                move |state: &mut PopoverState, _, window, cx| {
                                    state.dismiss(window, cx);
                                    let _ = weak
                                        .update(cx, |this, cx| this.choose_mode(mode, window, cx));
                                },
                            ))
                    });
                let content = v_flex()
                    .w_full()
                    .p(rems(6. / 16.))
                    .font_family(cx.theme().font_family.clone())
                    .child(
                        div()
                            .px_2()
                            .pt_1p5()
                            .pb_1()
                            .child(ui::section_label("Permissions")),
                    )
                    .children(rows)
                    .child(
                        div()
                            .px_2()
                            .pt_1p5()
                            .pb_1()
                            .text_size(rems(11. / 16.))
                            .text_color(ui::faint())
                            .child(match pending {
                                Some(next) => format!(
                                    "Switches to {} when the current turn ends.",
                                    name(next)
                                ),
                                None => {
                                    "Applies now to this conversation and to new ones.".to_string()
                                }
                            }),
                    );
                let pick = weak.clone();
                let list = modes.clone();
                let content = keys.list(
                    content,
                    list.len(),
                    move |i, state, window, cx| {
                        state.dismiss(window, cx);
                        let mode = list[i];
                        let _ = pick.update(cx, |this, cx| this.choose_mode(mode, window, cx));
                    },
                );
                ui::island(cx)
                    .w_full()
                    .child(ui::popover_in(
                        ElementId::Name("mode-popover-in".into()),
                        content,
                    ))
                    .into_any_element()
            })
    }
}

fn mode_style(mode: Option<PermissionMode>) -> (IconName, Hsla) {
    match mode {
        Some(PermissionMode::Normal) => (IconName::Shield, ui::muted()),
        Some(PermissionMode::Auto) => (IconName::Sparkles, ui::info()),
        Some(PermissionMode::Yolo) => (IconName::Zap, ui::warning()),
        Some(PermissionMode::SuperYolo) => (IconName::Flame, ui::danger()),
        Some(PermissionMode::Plan) => (IconName::ListTodo, ui::info()),
        Some(PermissionMode::ClaudeAuto) => (IconName::Sparkles, ui::info()),
        None => (IconName::Shield, ui::faint()),
    }
}
