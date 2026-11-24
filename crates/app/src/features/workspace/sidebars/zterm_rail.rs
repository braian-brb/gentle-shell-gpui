//! zanagsu: zterm's rail (ZANAGSU.md). With the flat frame and the tabs on
//! top, a narrow column at the left keeps the sidebar's information: every
//! workspace by its number (Alt+U I O … goes to it) with its activity dot,
//! and under the shown one its tabs as kind icons (agent, terminal, …) in
//! their state's colour.

use super::*;

/// Width of the rail.
const RAIL: f32 = 34.;
/// Height of one of its rows.
const RAIL_ROW: f32 = 24.;

impl Workspace {
    pub(in super::super) fn render_zterm_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rail = v_flex()
            .id("zterm-rail")
            .w(rems(RAIL / 16.))
            .flex_none()
            .h_full()
            .pt_1()
            .gap_px()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(ui::border());
        for space in self.sidebar_spaces() {
            rail = rail.child(self.rail_space(&space, cx));
            if space.current {
                for tab in self.sidebar_tabs(space.index) {
                    rail = rail.child(self.rail_tab(&tab, cx));
                }
            }
        }
        rail.into_any_element()
    }

    /// A workspace: its number, the accent bar when shown, the activity dot.
    fn rail_space(&self, space: &SpaceEntry, cx: &mut Context<Self>) -> Stateful<Div> {
        let index = space.index;
        let tip = space.tooltip();
        div()
            .id(("zterm-rail-space", index))
            .relative()
            .flex_none()
            .w_full()
            .h(rems(RAIL_ROW / 16.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|d| d.bg(ui::surface_hover()))
            .font_family(ui::mono())
            .text_size(ui::code_rems(12.))
            .text_color(if space.current { ui::fg() } else { ui::muted() })
            .when(space.current, |d| d.font_weight(FontWeight::BOLD))
            .child((index + 1).to_string())
            .when(space.current, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(rems(4. / 16.))
                        .bottom(rems(4. / 16.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(ui::petal()),
                )
            })
            .when_some(space.dot(), |d, (color, _)| {
                d.child(
                    div()
                        .absolute()
                        .right(rems(5. / 16.))
                        .top(rems(5. / 16.))
                        .size(rems(5. / 16.))
                        .rounded_full()
                        .bg(color),
                )
            })
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.follow_workspace(index, window, cx)),
            )
    }

    /// A tab of the shown workspace: its kind icon in its state's colour,
    /// lit when it's the one on screen; it acts like the sidebar's rows.
    fn rail_tab(&self, tab: &TabEntry, cx: &mut Context<Self>) -> AnyElement {
        let tip = tab.tooltip();
        let row = div()
            .id(SharedString::from(format!("zterm-rail-tab-{}", tab.id)))
            .flex_none()
            .w_full()
            .h(rems(RAIL_ROW / 16.))
            .flex()
            .items_center()
            .justify_center()
            .when(tab.shown, |d| d.bg(ui::surface_hover()))
            .hover(|d| d.bg(ui::surface_hover()))
            .child(Self::tab_icon(tab))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            });
        self.tab_row_behavior(row, tab, cx)
    }
}
