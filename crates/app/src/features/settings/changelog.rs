//! Version history in Updates. Fetch only the selected public source.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::services::changelog::{self, Note, Project, Texts};
use super::{SettingsView, layout::section, navigation::SettingsPage};
use crate::shared::{language, ui};

#[derive(Default)]
pub(super) struct Changelog {
    project: Project,
    loading: bool,
    result: Option<Result<Vec<Note>, String>>,
    expanded: Option<usize>,
    request: u64,
    _task: Option<Task<()>>,
}

impl Changelog {
    pub(super) fn needs_load(&self) -> bool {
        !self.loading && self.result.is_none()
    }
}

impl SettingsView {
    pub(crate) fn show_changelog(&mut self, cx: &mut Context<Self>) {
        self.navigate_to(SettingsPage::Updates, cx);
    }

    pub(super) fn load_changelog(&mut self, cx: &mut Context<Self>) {
        let project = self.changelog.project;
        let texts = Texts::of(cx);
        self.changelog.loading = true;
        self.changelog.result = None;
        self.changelog.expanded = None;
        self.changelog.request = self.changelog.request.wrapping_add(1);
        let request = self.changelog.request;
        self.changelog._task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { changelog::fetch(project, &texts) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.changelog.request == request {
                    this.changelog.loading = false;
                    this.changelog.expanded = result
                        .as_ref()
                        .ok()
                        .filter(|rows| !rows.is_empty())
                        .map(|_| 0);
                    this.changelog.result = Some(result);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn changelog_section(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.changelog;
        let project = state.project;
        let source = project.notes_url();
        let no_description = language::text(cx, "settings.updates.notes.empty");
        let header =
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(Project::ALL.into_iter().enumerate().map(|(index, target)| {
                    Button::new(("changelog-project", index))
                        .small()
                        .map(|button| {
                            if target == project {
                                button.primary()
                            } else {
                                button.ghost()
                            }
                        })
                        .label(target.name())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.changelog.project != target {
                                this.changelog.project = target;
                                this.load_changelog(cx);
                            }
                        }))
                }));
        let body: AnyElement = if state.loading {
            h_flex()
                .gap_2()
                .py_3()
                .text_xs()
                .text_color(ui::muted())
                .child(Spinner::new().small().color(ui::accent()))
                .child(language::text(cx, "settings.updates.notes.loading"))
                .into_any_element()
        } else {
            match &state.result {
                None => div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.updates.notes.load"))
                    .into_any_element(),
                Some(Err(error)) => div()
                    .text_xs()
                    .text_color(ui::warning())
                    .child(error.clone())
                    .into_any_element(),
                Some(Ok(notes)) if notes.is_empty() => div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.updates.notes.none"))
                    .into_any_element(),
                Some(Ok(notes)) => v_flex()
                    .gap_2()
                    .children(notes.iter().enumerate().map(|(index, note)| {
                        let expanded = state.expanded == Some(index);
                        v_flex()
                            .min_w_0()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(ui::border())
                            .child(
                                h_flex()
                                    .id(("changelog-version", index))
                                    .gap_2()
                                    .cursor_pointer()
                                    .child(
                                        Icon::new(if expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .small()
                                        .text_color(ui::muted()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .text_color(ui::fg())
                                            .child(note.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(ui::muted())
                                            .child(note.date.clone()),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.changelog.expanded =
                                            if expanded { None } else { Some(index) };
                                        cx.notify();
                                    })),
                            )
                            .when(expanded, |card| {
                                card.child(render_notes(
                                    project,
                                    state.request,
                                    index,
                                    &note.body,
                                    &no_description,
                                ))
                            })
                    }))
                    .into_any_element(),
            }
        };
        section(
            IconName::FileText,
            language::text(cx, "settings.updates.notes.section"),
        )
        .child(header)
        .child(
            div()
                .text_xs()
                .text_color(ui::muted())
                .child(language::text(cx, "settings.updates.notes.description")),
        )
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("changelog-refresh")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::RefreshCw))
                        .label(language::text(cx, "settings.updates.notes.refresh"))
                        .disabled(state.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.load_changelog(cx))),
                )
                .child(
                    Button::new("changelog-source")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::ExternalLink))
                        .label(language::text(cx, "settings.updates.notes.open_history"))
                        .on_click(move |_, _, cx| cx.open_url(&source)),
                ),
        )
        .child(body)
    }
}

/// Use the same themed Markdown as the conversation, without fetching
/// images or opening local files from external release notes.
fn render_notes(
    project: Project,
    request: u64,
    index: usize,
    body: &str,
    no_description: &str,
) -> Div {
    let content = if body.trim().is_empty() {
        no_description
    } else {
        body
    };
    div()
        .w_full()
        .min_w_0()
        .pt_2()
        .border_t_1()
        .border_color(ui::border())
        .text_sm()
        .text_color(ui::fg())
        .child(
            TextView::markdown(
                SharedString::from(format!("changelog-{request}-{index}")),
                content.to_string(),
            )
            .selectable(true)
            .style(ui::prose_style())
            .list_style(ui::prose_list_style())
            .image_source(|_| {
                ImageSource::Custom(Arc::new(|_, _| {
                    Some(Err(ImageCacheError::Asset("not loaded".into())))
                }))
            })
            .on_link_click(move |url, _, _, cx| {
                if let Some(url) = note_link(project, url) {
                    cx.open_url(&url);
                }
            }),
        )
}

/// Pi's changelog also links to documentation relative to its package.
/// Restrict external Markdown links to HTTP(S); never open local paths.
fn note_link(project: Project, url: &str) -> Option<String> {
    let url = url.trim();
    if url.starts_with("https://") || url.starts_with("http://") {
        return Some(url.to_string());
    }
    if project == Project::Pi
        && !url.is_empty()
        && !url.starts_with(['/', '#'])
        && !url.contains([':', '\\'])
    {
        return Some(format!(
            "https://github.com/earendil-works/pi/blob/main/packages/coding-agent/{url}"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Project, note_link};

    #[test]
    fn release_notes_only_open_web_links() {
        assert_eq!(
            note_link(Project::Pi, "docs/settings.md#models").as_deref(),
            Some(
                "https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/settings.md#models"
            )
        );
        assert_eq!(
            note_link(Project::Desktop, "https://github.com/example/repo").as_deref(),
            Some("https://github.com/example/repo")
        );
        for url in [
            "file:///etc/passwd",
            "C:\\secret",
            "javascript:alert(1)",
            "//host/path",
        ] {
            assert!(note_link(Project::Pi, url).is_none());
        }
        assert!(note_link(Project::Desktop, "README.md").is_none());
    }
}
