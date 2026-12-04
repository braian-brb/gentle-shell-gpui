//! The Configuration screen's building blocks: a titled card and its rows.

use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::*;

use crate::shared::ui;

pub(super) fn row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> impl IntoElement {
    labelled(label).child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(ui::code_rems(12.))
            .font_family(ui::mono())
            .text_color(ui::fg())
            .child(value.into()),
    )
}

/// A row whose value is still being checked: a small spinner and `text`.
pub(super) fn pending_row(
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> impl IntoElement {
    labelled(label).child(
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .text_xs()
            .text_color(ui::muted())
            .child(Spinner::new().xsmall().color(ui::muted()))
            .child(text.into()),
    )
}

fn labelled(label: impl Into<SharedString>) -> Div {
    let label = label.into();
    h_flex()
        .gap_3()
        .py_1()
        .items_start()
        .border_b_1()
        .border_color(ui::border().opacity(0.5))
        .child(
            div()
                .w(relative(0.32))
                .max_w(rems(180. / 16.))
                .flex_shrink_0()
                .truncate()
                .text_xs()
                .text_color(ui::muted())
                .child(label),
        )
}

pub(super) fn section(icon: IconName, title: impl Into<SharedString>) -> Div {
    ui::card().gap_0p5().p_4().child(
        h_flex()
            .pb_2()
            .gap_2()
            .child(Icon::new(icon).xsmall().text_color(ui::champagne()))
            .child(ui::section_label(title)),
    )
}

pub(super) fn or_dash(value: &Option<String>, fallback: &str) -> String {
    value.clone().unwrap_or_else(|| fallback.to_string())
}

/// A labelled control row, like the Notifications switches.
pub(super) fn control(label: impl Into<SharedString>, dim: bool, control: impl IntoElement) -> Div {
    let label = label.into();
    h_flex()
        .pt_2()
        .gap_2()
        .child(
            div()
                .w(rems(120. / 16.))
                .flex_shrink_0()
                .text_xs()
                .text_color(if dim { ui::faint() } else { ui::muted() })
                .child(label),
        )
        .child(control)
}
