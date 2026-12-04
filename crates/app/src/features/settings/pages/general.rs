//! Environment details, Gentle Shell's own status, the anonymous-usage-
//! telemetry consent and the existing onboarding checklist.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use pi_rpc::desktop_rpc::ShellStatus;

use super::super::{
    SettingsView,
    layout::{pending_row, row, section},
    shell_status::{status_rows, warns},
    snapshot::Snapshot,
};
use crate::shared::{language, ui};

pub(super) fn render(
    view: &SettingsView,
    snapshot: &Snapshot,
    cx: &mut Context<SettingsView>,
) -> Div {
    v_flex()
        .gap_3()
        .child(view.bug_report_section(cx))
        .child(view.diagnostics_section(cx))
        .child(gentle_shell_section(
            snapshot,
            view.load.probed(),
            view.shell_status.status.as_ref(),
            cx,
        ))
        .child(view.telemetry_section(cx))
        .child(view.runs_on_section(cx))
        .child(view.workspaces_section(cx))
        .child(
            section(
                IconName::CircleCheck,
                language::text(cx, "settings.general.setup.section"),
            )
            .child(view.setup.clone()),
        )
}

/// The homes and launcher, then, when the active agent tab's Shell offers
/// `get_status`, what `/gentle:status` reports and whether it warns.
/// Until the launcher's probe answers, its rows say they are checking.
fn gentle_shell_section(
    snapshot: &Snapshot,
    probed: bool,
    status: Option<&ShellStatus>,
    cx: &App,
) -> Div {
    let probing = |label| {
        pending_row(label, language::text(cx, "settings.general.shell.checking")).into_any_element()
    };
    section(IconName::SquareTerminal, "Gentle Shell")
        .child(if probed {
            row(
                language::text(cx, "settings.general.shell.home"),
                if snapshot.home_mode.is_empty() {
                    snapshot.agent.display().to_string()
                } else {
                    snapshot.home_mode.clone()
                },
            )
            .into_any_element()
        } else {
            probing(language::text(cx, "settings.general.shell.home"))
        })
        .child(row(
            language::text(cx, "settings.general.shell.agent_dir"),
            snapshot.agent.display().to_string(),
        ))
        .child(row(
            language::text(cx, "settings.general.shell.config_dir"),
            snapshot.config.display().to_string(),
        ))
        .child(if probed {
            row(
                language::text(cx, "settings.general.shell.launcher"),
                snapshot
                    .launcher
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| language::text(cx, "settings.general.shell.not_found")),
            )
            .into_any_element()
        } else {
            probing(language::text(cx, "settings.general.shell.launcher"))
        })
        .children(status.map(|status| status_block(status, cx)))
        .child(
            h_flex()
                .pt_2()
                .gap_2()
                .flex_wrap()
                .child({
                    let dir = snapshot.agent.clone();
                    Button::new("open-agent-dir")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::FolderOpen))
                        .label(language::text(cx, "settings.general.shell.open_agent_dir"))
                        .on_click(move |_, _, cx| cx.open_url(&format!("file://{}", dir.display())))
                })
                .child({
                    let dir = snapshot.config.clone();
                    Button::new("open-config-dir")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::FolderOpen))
                        .label(language::text(cx, "settings.general.shell.open_config_dir"))
                        .on_click(move |_, _, cx| cx.open_url(&format!("file://{}", dir.display())))
                }),
        )
}

/// `/gentle:status`'s facts: a chip with its severity, then one row each.
/// A warning points at `/gentle:doctor`, which repairs from a session.
fn status_block(status: &ShellStatus, cx: &App) -> Div {
    let warning = warns(status);
    v_flex()
        .child(
            h_flex()
                .pt_3()
                .pb_1()
                .gap_2()
                .child(ui::section_label(language::text(
                    cx,
                    "settings.general.status.section",
                )))
                .child(if warning {
                    ui::chip(
                        language::text(cx, "settings.general.status.needs_attention"),
                        ui::warning(),
                    )
                } else {
                    ui::chip(
                        language::text(cx, "settings.general.status.ok"),
                        ui::success(),
                    )
                })
                .children(warning.then(|| {
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "settings.general.status.doctor_hint"))
                })),
        )
        .children(
            status_rows(status, &|key| language::text(cx, key))
                .into_iter()
                .map(|(label, value)| row(label, value)),
        )
}
