//! zanagsu: zterm's rail (ZANAGSU.md). With the flat frame and the tabs on
//! top, a narrow column at the left keeps the sidebar's information: one
//! chip per workspace with its number (Alt+U I O … goes to it), nothing
//! else. The chip's border is its agents' heaviest state (the line running
//! round it while one works, amber when one asks); an agent that asks hangs
//! as a bubble on its top right corner, and the rest as small avatars on its
//! bottom edge. The shown workspace's tabs are the strip on top.

use super::*;

/// Width of the rail: room for a chip and its bubble.
const RAIL: f32 = 48.;
/// A chip's width, height and corner radius: flat, so more workspaces fit.
const CHIP_W: f32 = 37.;
pub(in crate::features::workspace) const CHIP_H: f32 = 19.;
const CHIP_RADIUS: f32 = 7.;
/// Between chips, so the avatars of one clear the bubble of the next.
pub(in crate::features::workspace) const CHIP_GAP: f32 = 10.;
/// An avatar's side, and how far each overlaps the one before.
const AVATAR: f32 = 11.;
const AVATAR_OVERLAP: f32 = 4.;
/// Avatars shown before the `+N`.
const AVATARS: usize = 3;

fn r(px_at_16: f32) -> Rems {
    rems(px_at_16 / 16.)
}

/// What runs in a pane, for its icon.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::features::workspace) enum Who {
    Claude,
    Pi,
    Shell,
}

/// An agent's state, heaviest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::features::workspace) enum St {
    Ask,
    Err,
    Work,
    Done,
    Idle,
}

impl St {
    fn color(self) -> Hsla {
        match self {
            St::Ask => ui::warning(),
            St::Err => ui::danger(),
            St::Work => ui::accent(),
            St::Done => ui::success(),
            St::Idle => ui::muted(),
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::features::workspace) struct RailAgent {
    pub who: Who,
    pub st: St,
}

/// The heaviest state of `agents`, idle when there are none.
fn heaviest(agents: &[RailAgent]) -> St {
    agents.iter().map(|a| a.st).min().unwrap_or(St::Idle)
}

impl Who {
    fn color(self) -> Hsla {
        match self {
            Who::Claude => rgb(0xe98a5c).into(),
            Who::Pi => rgb(0xb9a3ff).into(),
            Who::Shell => ui::fg(),
        }
    }
}

/// A kind icon drawn as strokes on a 24-unit grid: Claude's six-spoke
/// asterisk, Pi's π, a shell's `>_`.
fn kind_icon(who: Who, color: Hsla, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let s = f32::from(bounds.size.width) / 24.;
            let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let at = |(x, y): (f32, f32)| point(px(ox + x * s), px(oy + y * s));
            let spoke = |deg: f32| {
                let (sin, cos) = deg.to_radians().sin_cos();
                vec![
                    (12. + 10. * cos, 12. + 10. * sin),
                    (12. - 10. * cos, 12. - 10. * sin),
                ]
            };
            let lines: Vec<Vec<(f32, f32)>> = match who {
                Who::Claude => vec![spoke(90.), spoke(30.), spoke(150.)],
                Who::Pi => vec![
                    vec![(4., 7.), (20., 7.)],
                    vec![(9., 7.), (9., 19.)],
                    vec![(15., 7.), (15., 16.), (16., 18.5), (18.5, 19.)],
                ],
                Who::Shell => vec![
                    vec![(5., 7.), (10., 12.), (5., 17.)],
                    vec![(12., 18.), (19., 18.)],
                ],
            };
            for line in lines {
                let mut path = gpui_kit::PathBuilder::stroke(px(3. * s));
                path.move_to(at(line[0]));
                for p in &line[1..] {
                    path.line_to(at(*p));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .flex_none()
    .size(r(size))
}

/// A space's chip: its orchestrator (`lead` of `agents`) big in the middle
/// and `number` small in the corner (just the number when it has no panes),
/// the border of its heaviest state, the bubble of the one that asks or
/// failed, and the others hanging on its bottom edge. `current` marks the
/// shown one. Shared by zterm's rail and the compact mirror rail.
pub(in crate::features::workspace) fn rail_chip(
    number: impl ToString,
    current: bool,
    agents: &[RailAgent],
    lead: Option<usize>,
    reduce_motion: bool,
) -> Div {
    let number_text = number.to_string();
    let st = heaviest(&agents);
    let urgent = agents
        .iter()
        .position(|a| matches!(a.st, St::Ask | St::Err));
    let rest: Vec<RailAgent> = agents
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != urgent && Some(*i) != lead)
        .map(|(_, a)| *a)
        .collect();
    let urgent = urgent.map(|i| agents[i]);

    // The shown one stands out on every channel: the bar on the rail's
    // edge, the accent fill, the bright bold number, and an accent border
    // when no state draws one.
    let number = if current {
        ui::fg()
    } else if st == St::Idle {
        ui::faint()
    } else {
        ui::muted()
    };
    let border = match st {
        St::Idle if current => Some(
            div()
                .absolute()
                .inset_0()
                .rounded(r(CHIP_RADIUS))
                .border_1()
                .border_color(ui::accent()),
        ),
        St::Idle => None,
        St::Work => Some(
            div()
                .absolute()
                .inset_0()
                .rounded(r(CHIP_RADIUS))
                .border_1()
                .border_color(st.color().opacity(0.3))
                .child(ui::tab_work_orbit(r(CHIP_RADIUS), reduce_motion)),
        ),
        St::Done => Some(
            div()
                .absolute()
                .inset_0()
                .rounded(r(CHIP_RADIUS))
                .border_1()
                .border_color(st.color().opacity(0.4)),
        ),
        St::Ask | St::Err => Some(
            div()
                .absolute()
                .inset_0()
                .rounded(r(CHIP_RADIUS))
                .border_1()
                .border_color(st.color()),
        ),
    };
    // The one that asks or failed: a bubble on the top right corner.
    let bubble = urgent.map(|a| {
        h_flex()
            .absolute()
            .top(r(-9.))
            .right(r(-5.))
            .h(r(13.))
            .px(r(3.))
            .gap(px(1.))
            .items_center()
            .rounded_tl(r(7.))
            .rounded_tr(r(7.))
            .rounded_br(r(7.))
            .rounded_bl(px(2.))
            .bg(a.st.color())
            .text_color(ui::panel())
            .text_size(r(8.))
            .line_height(r(13.))
            .font_weight(FontWeight::EXTRA_BOLD)
            .child(kind_icon(a.who, ui::panel(), 7.))
            .child(if a.st == St::Ask { "?" } else { "!" })
    });
    // The rest hang on the bottom edge, the first on top: in reverse
    // order on a reversed row, so the later ones paint under it.
    let hang = (!rest.is_empty()).then(|| {
        let mut items: Vec<AnyElement> = rest
            .iter()
            .take(AVATARS)
            .enumerate()
            .map(|(i, a)| {
                div()
                    .flex_none()
                    .size(r(AVATAR))
                    .rounded_full()
                    .bg(ui::panel())
                    .border_1()
                    .border_color(a.st.color())
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(i > 0, |d| d.ml(r(-AVATAR_OVERLAP)))
                    .when(a.st == St::Idle, |d| d.opacity(0.7))
                    .child(kind_icon(a.who, a.who.color(), 7.))
                    .into_any_element()
            })
            .collect();
        if rest.len() > AVATARS {
            let hidden = heaviest(&rest[AVATARS..]);
            items.push(
                div()
                    .flex_none()
                    .ml(r(-AVATAR_OVERLAP))
                    .h(r(AVATAR))
                    .min_w(r(13.))
                    .px(r(2.))
                    .rounded_full()
                    .bg(hidden.color())
                    .text_color(ui::panel())
                    .text_size(r(7.))
                    .line_height(r(AVATAR))
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .flex()
                    .justify_center()
                    .child(format!("+{}", rest.len() - AVATARS))
                    .into_any_element(),
            );
        }
        items.reverse();
        h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom(r(-7.))
            .flex_row_reverse()
            .justify_center()
            .children(items)
    });

    div()
        .relative()
        .flex_none()
        .w(r(CHIP_W))
        .h(r(CHIP_H))
        .rounded(r(CHIP_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .font_family(ui::mono())
        .text_color(number)
        .when(current, |d| d.bg(ui::accent().opacity(0.28)))
        .when(!current, |d| d.hover(|d| d.bg(ui::surface_hover())))
        // The orchestrator big in the middle, the number small in the
        // corner; an empty workspace keeps its number in the middle.
        .map(|d| match lead.map(|i| agents[i].who) {
            // Pushed right: the chip is wide and a two-digit number would touch it.
            Some(who) => d.pl(r(6.)).child(kind_icon(who, who.color(), 12.)).child(
                div()
                    .absolute()
                    .top(r(2.))
                    .left(r(3.))
                    .text_size(r(8.))
                    .line_height(r(8.))
                    .font_weight(if current {
                        FontWeight::BOLD
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .child(number_text.clone()),
            ),
            None => d
                .text_size(ui::code_rems(13.))
                .when(current, |d| d.font_weight(FontWeight::BOLD))
                .child(number_text.clone()),
        })
        .children(border)
        .children(hang)
        .children(bubble)
}

/// The bar on the rail's left edge beside the shown space's chip.
pub(in crate::features::workspace) fn current_bar() -> Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(px(3.))
        .rounded_r(px(2.))
        .bg(ui::accent())
}

/// The orchestrator of `agents`: the first agent in tab order, else the
/// first shell.
pub(in crate::features::workspace) fn rail_lead(agents: &[RailAgent]) -> Option<usize> {
    agents
        .iter()
        .position(|a| a.who != Who::Shell)
        .or((!agents.is_empty()).then_some(0))
}

impl Workspace {
    pub(in super::super) fn render_zterm_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rail = v_flex()
            .id("zterm-rail")
            .w(r(RAIL))
            .flex_none()
            .h_full()
            .pt(r(14.))
            .pb(r(14.))
            .gap(r(CHIP_GAP))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(ui::border());
        for space in self.sidebar_spaces() {
            rail = rail.child(self.rail_space(&space, cx));
        }
        rail.into_any_element()
    }

    /// The agents and shells of workspace `index`, one per pane: a built
    /// tab's live panes with their state, an unbuilt one's saved panes idle
    /// (a saved agent is a plain Pi one: the layout keeps no agent type).
    fn rail_agents(&self, index: usize) -> Vec<RailAgent> {
        let Some(space) = self.spaces.get(index) else {
            return Vec::new();
        };
        let mut agents = Vec::new();
        for tab in &space.tabs {
            match &tab.state {
                TabState::Built { tree, .. } => {
                    for id in tree.leaves() {
                        let Some(pane) = self.panes.get(&id) else {
                            continue;
                        };
                        let who = match pane.item.kind {
                            PaneKind::Agent if pane.direct || pane.follow => Who::Claude,
                            PaneKind::Agent => Who::Pi,
                            PaneKind::Terminal => Who::Shell,
                            _ => continue,
                        };
                        let st = if pane.needs_you {
                            St::Ask
                        } else if pane.running {
                            St::Work
                        } else {
                            St::Idle
                        };
                        agents.push(RailAgent { who, st });
                    }
                }
                TabState::Unbuilt(saved) => {
                    for pane in saved.layout.leaves() {
                        let who = match pane.kind {
                            PaneKind::Agent => Who::Pi,
                            PaneKind::Terminal => Who::Shell,
                            _ => continue,
                        };
                        agents.push(RailAgent { who, st: St::Idle });
                    }
                }
            }
        }
        agents
    }

    /// A workspace: its chip, a click goes there.
    fn rail_space(&self, space: &SpaceEntry, cx: &mut Context<Self>) -> Stateful<Div> {
        let index = space.index;
        let agents = self.rail_agents(index);
        let lead = rail_lead(&agents);
        let tip: SharedString = match lead.map(|i| agents[i].who) {
            Some(Who::Claude) => format!("{} · Claude", space.tooltip(cx)).into(),
            Some(Who::Pi) => format!("{} · Pi", space.tooltip(cx)).into(),
            _ => space.tooltip(cx),
        };
        let chip = rail_chip(index + 1, space.current, &agents, lead, cx.reduce_motion());

        div()
            .id(("zterm-rail-space", index))
            .relative()
            .flex_none()
            .w_full()
            .h(r(CHIP_H))
            .flex()
            .justify_center()
            .cursor_pointer()
            .child(chip)
            .when(space.current, |d| d.child(current_bar()))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.follow_workspace(index, window, cx)),
            )
    }
}
