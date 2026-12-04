//! The Theme section: the app's theme grid, the window's glass
//! (transparency, blur, opacity), and sharing themes (export one as a
//! `.gentletheme` file, import one from a file, a link or a drop).

use std::path::PathBuf;
use std::time::Duration;

use gentle_core::interface_size;
use gentle_core::panel_borders::PanelBorders;
use gentle_core::theme_decorations::ThemeDecorations;
use gentle_core::typing_kisses::TypingKisses;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::section;
use crate::shared::backdrop::{self, SHARE_EXTENSION};
use crate::shared::{language, themes, ui};

/// A shared theme bigger than this isn't downloaded.
const MAX_DOWNLOAD: u64 = 32 << 20;

/// What each kiss choice is called, as the catalog key of its label.
fn kisses_key(choice: TypingKisses) -> &'static str {
    match choice {
        TypingKisses::Auto => "settings.appearance.theme.typing_kisses_auto",
        TypingKisses::Off => "settings.toggle.off",
    }
}

/// One line next to the kiss choice, as the catalog key of its summary.
fn kisses_summary_key(choice: TypingKisses) -> &'static str {
    match choice {
        TypingKisses::Auto => "settings.appearance.theme.typing_kisses_summary_auto",
        TypingKisses::Off => "settings.appearance.theme.typing_kisses_summary_off",
    }
}

/// What each decorations choice is called, as the catalog key of its label.
fn decorations_key(choice: ThemeDecorations) -> &'static str {
    match choice {
        ThemeDecorations::Shown => "settings.toggle.show",
        ThemeDecorations::Hidden => "settings.toggle.hide",
    }
}

/// One line next to the decorations choice, as the catalog key of its summary.
fn decorations_summary_key(choice: ThemeDecorations) -> &'static str {
    match choice {
        ThemeDecorations::Shown => "settings.appearance.theme.decorations_summary_shown",
        ThemeDecorations::Hidden => "settings.appearance.theme.decorations_summary_hidden",
    }
}

/// What each border choice is called, as the catalog key of its label.
fn borders_key(choice: PanelBorders) -> &'static str {
    match choice {
        PanelBorders::Off => "settings.toggle.off",
        PanelBorders::Theme => "settings.appearance.theme.panel_borders_theme",
        PanelBorders::Neutral => "settings.appearance.theme.panel_borders_neutral",
        PanelBorders::Custom => "settings.appearance.theme.panel_borders_custom",
    }
}

/// One line next to the border choice, as the catalog key of its summary.
fn borders_summary_key(choice: PanelBorders) -> &'static str {
    match choice {
        PanelBorders::Off => "settings.appearance.theme.panel_borders_summary_off",
        PanelBorders::Theme => "settings.appearance.theme.panel_borders_summary_theme",
        PanelBorders::Neutral => "settings.appearance.theme.panel_borders_summary_neutral",
        PanelBorders::Custom => "settings.appearance.theme.panel_borders_summary_custom",
    }
}

/// Sharing themes: the link field and how the last import or export went.
pub(super) struct ThemeShare {
    url: Entity<InputState>,
    /// `(text, failed)`.
    note: Option<(String, bool)>,
    /// A link being downloaded.
    busy: bool,
    _url: Subscription,
}

impl ThemeShare {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let placeholder = language::text(cx, "settings.appearance.theme.import_placeholder");
        let url = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(
            &url,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let link = input.read(cx).value().trim().to_string();
                    if !link.is_empty() {
                        input.update(cx, |s, cx| s.set_value("", window, cx));
                        this.import_theme_link(link, cx);
                    }
                }
            },
        );
        Self {
            url,
            note: None,
            busy: false,
            _url: subscription,
        }
    }
}

impl SettingsView {
    fn theme_note(&mut self, note: Result<String, String>, cx: &mut Context<Self>) {
        self.theme_share.note = Some(match note {
            Ok(text) => (text, false),
            Err(text) => (text, true),
        });
        cx.notify();
    }

    fn install_theme(&mut self, text: Result<String, String>, cx: &mut Context<Self>) {
        let added = language::text(cx, "settings.appearance.theme.added");
        let switched = language::text(cx, "settings.appearance.theme.added_hint");
        let result = text.and_then(|text| themes::install_shared(&text, cx));
        self.theme_note(
            result.map(|name| format!("{added} \u{201c}{name}\u{201d} {switched}")),
            cx,
        );
    }

    /// Import… : pick `.gentletheme` (or theme `.json`) files.
    fn import_theme_files(&mut self, cx: &mut Context<Self>) {
        let prompt = language::text(cx, "settings.appearance.theme.import_prompt");
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.import_theme_paths(paths, cx));
        })
        .detach();
    }

    fn import_theme_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let couldnt_read = language::text(cx, "settings.appearance.theme.couldnt_read");
        for path in paths {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("{couldnt_read} {}: {e}", path.display()));
            self.install_theme(text, cx);
        }
    }

    fn import_theme_link(&mut self, link: String, cx: &mut Context<Self>) {
        let couldnt_download = language::text(cx, "settings.appearance.theme.couldnt_download");
        if !(link.starts_with("https://") || link.starts_with("http://")) {
            self.theme_note(
                Err(language::text(cx, "settings.appearance.theme.link_prefix")),
                cx,
            );
            return;
        }
        self.theme_share.busy = true;
        cx.notify();
        let download = cx.background_executor().spawn(async move {
            let agent: ureq::Agent = crate::shared::http::config()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .into();
            let mut response = agent
                .get(&link)
                .call()
                .map_err(|e| format!("{couldnt_download}: {e}"))?;
            if !response.status().is_success() {
                return Err(format!("{couldnt_download}: HTTP {}", response.status()));
            }
            response
                .body_mut()
                .with_config()
                .limit(MAX_DOWNLOAD)
                .read_to_string()
                .map_err(|e| format!("{couldnt_download}: {e}"))
        });
        cx.spawn(async move |this, cx| {
            let text = download.await;
            let _ = this.update(cx, |this, cx| {
                this.theme_share.busy = false;
                this.install_theme(text, cx);
            });
        })
        .detach();
    }

    /// Share: save the theme as one `.gentletheme` file, scene and image inside.
    fn share_theme(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(theme) = cx.global::<themes::Themes>().catalog.get(index).cloned() else {
            return;
        };
        let (stem, text) = match themes::share_text(&theme) {
            Some(Ok(shared)) => shared,
            Some(Err(err)) => {
                let couldnt_share = language::text(cx, "settings.appearance.theme.couldnt_share");
                return self.theme_note(Err(format!("{couldnt_share}: {err}")), cx);
            }
            None => return,
        };
        let saved = language::text(cx, "settings.appearance.theme.saved");
        let saved_hint = language::text(cx, "settings.appearance.theme.saved_hint");
        let couldnt_save = language::text(cx, "settings.appearance.theme.couldnt_save");
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.{SHARE_EXTENSION}")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = std::fs::write(&path, text)
                .map(|()| format!("{saved} {}: {saved_hint}", path.display()))
                .map_err(|e| format!("{couldnt_save}: {e}"));
            let _ = this.update(cx, |this, cx| {
                if written.is_ok() {
                    cx.reveal_path(&path);
                }
                this.theme_note(written, cx);
            });
        })
        .detach();
    }

    /// Tern-style theme grid: a card per theme drawn in its own colors;
    /// clicking applies it to every window and remembers it. Above it, the
    /// Transparency, Blur and Opacity sliders set the glass and a stepper
    /// sets the interface size.
    pub(super) fn theme_section(&self, cx: &mut Context<Self>) -> Div {
        let state = cx.global::<themes::Themes>();
        let groups = [
            (themes::Source::Gentle, "Gentle Shell".to_string()),
            (
                themes::Source::App,
                language::text(cx, "settings.appearance.theme.group_animated"),
            ),
            (
                themes::Source::Pi,
                language::text(cx, "settings.appearance.theme.group_pi"),
            ),
            (
                themes::Source::Builtin,
                language::text(cx, "settings.appearance.theme.group_popular"),
            ),
        ];
        let glass = state.glass;
        let size = state.interface_size;
        let active = state.active_theme().clone();
        let decorations = backdrop::decorations(cx);
        let shown = backdrop::shown(cx);
        // Blur softens the theme's own picture or scene; a sky gradient is
        // already soft, and without a backdrop there is nothing to blur.
        let blurrable = shown.is_some_and(|b| b.image.is_some() || b.scene.is_some());
        let moves = shown.is_some_and(backdrop::Backdrop::moves);
        let blur_note = match shown {
            None if active.background.is_some() => {
                language::text(cx, "settings.appearance.theme.blur_hidden")
            }
            _ if !blurrable => language::text(cx, "settings.appearance.theme.blur_none"),
            Some(b) if b.scene.is_some() && b.image.is_none() => {
                language::text(cx, "settings.appearance.theme.blur_scene")
            }
            Some(b) if b.scene.is_some() => {
                language::text(cx, "settings.appearance.theme.blur_picture_and_scene")
            }
            _ => language::text(cx, "settings.appearance.theme.blur_hint"),
        };
        let scene_stopped = language::text(cx, "settings.appearance.theme.scene_stopped");
        let mut card = section(
            IconName::Sparkles,
            language::text(cx, "settings.appearance.theme.section"),
        )
        .child(div().pt_1().pb_1().child(ui::section_label(language::text(
            cx,
            "settings.appearance.theme.window_interface",
        ))))
        .child(glass_row(
            language::text(cx, "settings.appearance.theme.transparency"),
            &self.glass.transparency,
            glass.transparency,
            language::text(cx, "settings.appearance.theme.transparency_hint"),
            true,
        ))
        .child(glass_row(
            language::text(cx, "settings.appearance.theme.blur"),
            &self.glass.blur,
            glass.blur,
            blur_note,
            blurrable,
        ))
        .child(glass_row(
            language::text(cx, "settings.appearance.theme.opacity"),
            &self.glass.opacity,
            glass.opacity,
            language::text(cx, "settings.appearance.theme.opacity_hint"),
            true,
        ))
        // Only a theme with decorations has something to hide.
        .when(active.background.is_some(), |d| {
            let labels: Vec<String> = ThemeDecorations::ALL
                .iter()
                .map(|choice| language::text(cx, decorations_key(*choice)))
                .collect();
            d.child(
                h_flex()
                    .pb_2()
                    .gap_3()
                    .items_start()
                    .child(
                        div()
                            .w(rems(120. / 16.))
                            .text_sm()
                            .text_color(ui::muted())
                            .child(language::text(cx, "settings.appearance.theme.decorations")),
                    )
                    .child(ui::segmented(
                        "theme-decorations",
                        &labels,
                        ThemeDecorations::ALL.iter().position(|c| *c == decorations),
                        cx.listener(|_, index: &usize, _, cx| {
                            backdrop::set_decorations(ThemeDecorations::ALL[*index], cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(ui::faint())
                            .child(language::text(cx, decorations_summary_key(decorations))),
                    ),
            )
        })
        .child(interface_size_row(size, cx))
        .child(div().pt_1().pb_1().child(ui::section_label(language::text(
            cx,
            "settings.appearance.theme.fonts",
        ))))
        // Above the rows, so a picker opening below never covers it.
        .child(self.reading_desk(cx))
        .children(self.fonts_rows(cx))
        .when(moves, |d| {
            let motion = backdrop::motion(cx);
            let labels: Vec<String> = backdrop::Motion::ALL
                .iter()
                .map(|m| language::text(cx, m.label_key()))
                .collect();
            let motion_tooltip =
                language::text(cx, "settings.appearance.theme.scene_motion_tooltip");
            // What the choice does, or why
            // the power state overrides it; the rules sit in the tooltip.
            let note = language::text(
                cx,
                backdrop::power_note_key(cx).unwrap_or_else(|| motion.summary_key()),
            );
            d.child(
                h_flex()
                    .pb_2()
                    .gap_3()
                    .child(
                        div()
                            .w(rems(120. / 16.))
                            .text_sm()
                            .text_color(ui::muted())
                            .child(language::text(cx, "settings.appearance.theme.scene_motion")),
                    )
                    .child(ui::segmented(
                        "backdrop-motion",
                        &labels,
                        backdrop::Motion::ALL.iter().position(|m| *m == motion),
                        cx.listener(|_, index: &usize, _, cx| {
                            backdrop::set_motion(backdrop::Motion::ALL[*index], cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_start()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(ui::faint())
                                    .child(note),
                            )
                            .child(
                                // Informational only: no click, just the tooltip.
                                div()
                                    .id("backdrop-motion-info")
                                    .flex_none()
                                    .child(
                                        Icon::new(IconName::Info).xsmall().text_color(ui::faint()),
                                    )
                                    // Three short lines: the tooltip has no width of its own.
                                    .tooltip(move |window, cx| {
                                        ui::tooltip(motion_tooltip.clone()).build(window, cx)
                                    }),
                            ),
                    ),
            )
        })
        .child({
            let choice = crate::shared::kisses::typing(cx);
            let labels: Vec<String> = TypingKisses::ALL
                .iter()
                .map(|choice| language::text(cx, kisses_key(*choice)))
                .collect();
            h_flex()
                .pb_2()
                .gap_3()
                .items_start()
                .child(
                    div()
                        .w(rems(120. / 16.))
                        .text_sm()
                        .text_color(ui::muted())
                        .child(language::text(
                            cx,
                            "settings.appearance.theme.typing_kisses",
                        )),
                )
                .child(ui::segmented(
                    "typing-kisses",
                    &labels,
                    TypingKisses::ALL.iter().position(|c| *c == choice),
                    cx.listener(|_, index: &usize, _, cx| {
                        crate::shared::kisses::set_typing(TypingKisses::ALL[*index], cx);
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, kisses_summary_key(choice))),
                )
        })
        .child({
            let choice = crate::shared::panel_borders::choice(cx);
            let labels: Vec<String> = PanelBorders::ALL
                .iter()
                .map(|choice| language::text(cx, borders_key(*choice)))
                .collect();
            h_flex()
                .pb_2()
                .gap_3()
                .items_start()
                .child(
                    div()
                        .w(rems(120. / 16.))
                        .text_sm()
                        .text_color(ui::muted())
                        .child(language::text(
                            cx,
                            "settings.appearance.theme.panel_borders",
                        )),
                )
                .child(ui::segmented(
                    "panel-borders",
                    &labels,
                    PanelBorders::ALL.iter().position(|c| *c == choice),
                    cx.listener(|_, index: &usize, _, cx| {
                        crate::shared::panel_borders::set(PanelBorders::ALL[*index], cx);
                        cx.notify();
                    }),
                ))
                .when(choice == PanelBorders::Custom, |row| {
                    row.child(
                        ColorPicker::new(&self.panel_border_color.picker)
                            .small()
                            .accessibility_label(language::text(
                                cx,
                                "settings.appearance.theme.panel_border_color",
                            )),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, borders_summary_key(choice))),
                )
        })
        .when(active.oled, |d| {
            d.child(
                div()
                    .pb_2()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.appearance.theme.oled")),
            )
        })
        .when_some(backdrop::scene_error(&active.name), |d, error| {
            d.child(
                div()
                    .pb_2()
                    .text_xs()
                    .text_color(ui::danger())
                    .child(format!("{scene_stopped}: {error}")),
            )
        });
        let cards_of = |source: themes::Source, cx: &mut Context<Self>| -> Vec<Stateful<Div>> {
            let state = cx.global::<themes::Themes>();
            let entries: Vec<(usize, themes::Theme)> = state
                .catalog
                .iter()
                .enumerate()
                .filter(|(_, t)| t.source == source)
                .map(|(i, t)| (i, t.clone()))
                .collect();
            let active = state.active;
            entries
                .into_iter()
                .map(|(i, t)| theme_card(i, &t, i == active, cx))
                .collect()
        };
        card = card.child(div().pt_3().pb_1().child(ui::section_label(language::text(
            cx,
            "settings.appearance.theme.library",
        ))));
        for (source, label) in groups {
            let cards = cards_of(source, cx);
            if cards.is_empty() {
                continue;
            }
            card = card
                .child(div().pt_2().pb_1p5().child(ui::section_label(label)))
                .when(source == themes::Source::App, |d| {
                    d.child(self.share_bar(cx))
                })
                .child(div().grid().grid_cols(4).gap_2().children(cards));
        }
        card
    }

    /// Above the animated themes: how to get more, and importing them.
    fn share_bar(&self, cx: &mut Context<Self>) -> Div {
        let share = &self.theme_share;
        v_flex()
            .gap_2()
            .pb_2()
            .child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(
                        cx,
                        "settings.appearance.theme.share_description",
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&share.url).small()))
                    .when(share.busy, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(language::text(cx, "settings.appearance.theme.downloading")),
                        )
                    })
                    .child(
                        Button::new("theme-import")
                            .small()
                            .icon(Icon::new(IconName::Download))
                            .label(language::text(cx, "settings.appearance.theme.import"))
                            .on_click(cx.listener(|this, _, _, cx| this.import_theme_files(cx))),
                    )
                    .when_some(themes::app_themes_dir(), |d, dir| {
                        d.child(
                            Button::new("theme-folder")
                                .small()
                                .ghost()
                                .icon(Icon::new(IconName::FolderOpen))
                                .tooltip(language::text(
                                    cx,
                                    "settings.appearance.theme.open_folder",
                                ))
                                .on_click(move |_, _, cx| {
                                    let _ = std::fs::create_dir_all(&dir);
                                    cx.open_url(&format!("file://{}", dir.display()))
                                }),
                        )
                    }),
            )
            .when_some(share.note.clone(), |d, (text, failed)| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(if failed { ui::danger() } else { ui::success() })
                        .child(text),
                )
            })
    }

    /// Theme files dropped on the section are imported.
    pub(super) fn theme_drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let themes: Vec<PathBuf> = paths
            .paths()
            .iter()
            .filter(|p| {
                p.extension()
                    .is_some_and(|x| x == SHARE_EXTENSION || x == "json")
            })
            .cloned()
            .collect();
        if !themes.is_empty() {
            self.import_theme_paths(themes, cx);
        }
    }
}

/// Panel borders' custom color: the picker, seeded with the saved color
/// (else the theme's border, so a first pick starts from what Theme shows).
pub(super) struct PanelBorderColor {
    picker: Entity<ColorPickerState>,
    _change: Subscription,
}

impl PanelBorderColor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let initial =
            crate::shared::panel_borders::custom_color(cx).unwrap_or_else(ui::border_strong);
        let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(initial));
        let change = cx.subscribe(&picker, |_, _, event: &ColorPickerEvent, cx| {
            let ColorPickerEvent::Change(Some(color)) = event else {
                return;
            };
            crate::shared::panel_borders::set_color(*color, cx);
            cx.notify();
        });
        Self {
            picker,
            _change: change,
        }
    }
}

/// The Appearance sliders, 0–100 % each (`themes::Glass`).
pub(super) struct GlassSliders {
    transparency: Entity<SliderState>,
    blur: Entity<SliderState>,
    opacity: Entity<SliderState>,
    _changes: [Subscription; 3],
}

impl GlassSliders {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        let glass = cx.global::<themes::Themes>().glass;
        let (transparency, a) = glass_slider(glass.transparency, |g, v| g.transparency = v, cx);
        let (blur, b) = glass_slider(glass.blur, |g, v| g.blur = v, cx);
        let (opacity, c) = glass_slider(glass.opacity, |g, v| g.opacity = v, cx);
        Self {
            transparency,
            blur,
            opacity,
            _changes: [a, b, c],
        }
    }
}

/// One Appearance slider at `value` (0–1), setting its part of the glass
/// with `set`. Dragging applies live; the file is written once, on release.
fn glass_slider(
    value: f32,
    set: fn(&mut themes::Glass, f32),
    cx: &mut Context<SettingsView>,
) -> (Entity<SliderState>, Subscription) {
    let slider = cx.new(|_| {
        SliderState::new()
            .min(0.)
            .max(100.)
            .step(1.)
            .default_value((value * 100.).round())
    });
    let subscription = cx.subscribe(&slider, move |_, _, event: &SliderEvent, cx| {
        let (value, persist) = match event {
            SliderEvent::Change(value) => (value.start(), false),
            SliderEvent::Release(value) => (value.start(), true),
        };
        let mut glass = cx.global::<themes::Themes>().glass;
        set(&mut glass, value / 100.);
        themes::set_glass(glass, persist, cx);
    });
    (slider, subscription)
}

/// A labelled 0–100 % slider with a line saying what it does.
fn glass_row(
    label: impl Into<SharedString>,
    slider: &Entity<SliderState>,
    value: f32,
    note: impl Into<SharedString>,
    enabled: bool,
) -> Div {
    let label = label.into();
    let note = note.into();
    let percent = (value * 100.).round();
    v_flex()
        .pb_2()
        .gap_0p5()
        .child(
            h_flex()
                .gap_3()
                .child(
                    div()
                        .w(rems(120. / 16.))
                        .text_sm()
                        .text_color(ui::muted())
                        .child(label.clone()),
                )
                .child(
                    div().flex_1().child(
                        Slider::new(slider)
                            .horizontal()
                            .disabled(!enabled)
                            .accessibility_label(label),
                    ),
                )
                .child(
                    div()
                        .w(rems(44. / 16.))
                        .text_right()
                        .text_size(ui::code_rems(14.))
                        .font_family(ui::mono())
                        .text_color(if enabled { ui::fg() } else { ui::faint() })
                        .child(format!("{percent:.0}%")),
                ),
        )
        .child(
            div()
                // Under the slider, past the label column and its gap.
                .pl(rems(132. / 16.))
                .text_xs()
                .text_color(ui::faint())
                .child(note),
        )
}

/// Interface size: smaller and bigger a step at a time (also via the
/// platform's shortcut keys), back to 100 %, and the size now.
fn interface_size_row(size: u16, cx: &App) -> Div {
    let keys = format!(
        "{} {} · {} {} · {} {}",
        ui::shortcut("="),
        language::text(cx, "settings.appearance.theme.size_keys_bigger"),
        ui::shortcut("-"),
        language::text(cx, "settings.appearance.theme.size_keys_smaller"),
        ui::shortcut("0"),
        language::text(cx, "settings.appearance.theme.size_keys_resets")
    );
    h_flex()
        .pb_2()
        .gap_3()
        .child(
            div()
                .w(rems(120. / 16.))
                .text_sm()
                .text_color(ui::muted())
                .child(language::text(
                    cx,
                    "settings.appearance.theme.interface_size",
                )),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    Button::new("interface-smaller")
                        .small()
                        .icon(Icon::new(IconName::Minus))
                        .tooltip(language::text(cx, "settings.appearance.theme.size_smaller"))
                        .disabled(size <= interface_size::MIN)
                        .on_click(move |_, _, cx| {
                            themes::set_interface_size(interface_size::smaller(size), cx)
                        }),
                )
                .child(
                    Button::new("interface-bigger")
                        .small()
                        .icon(Icon::new(IconName::Plus))
                        .tooltip(language::text(cx, "settings.appearance.theme.size_bigger"))
                        .disabled(size >= interface_size::MAX)
                        .on_click(move |_, _, cx| {
                            themes::set_interface_size(interface_size::bigger(size), cx)
                        }),
                )
                .when(size != interface_size::DEFAULT, |d| {
                    d.child(
                        Button::new("interface-reset")
                            .small()
                            .ghost()
                            .label(language::text(cx, "settings.appearance.theme.size_reset"))
                            .on_click(|_, _, cx| {
                                themes::set_interface_size(interface_size::DEFAULT, cx)
                            }),
                    )
                })
                .child(
                    div()
                        .pl_2()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(keys),
                ),
        )
        .child(
            div()
                .w(rems(44. / 16.))
                .text_right()
                .text_size(ui::code_rems(14.))
                .font_family(ui::mono())
                .text_color(ui::fg())
                .child(format!("{size}%")),
        )
}

fn theme_card(
    index: usize,
    theme: &themes::Theme,
    selected: bool,
    cx: &mut Context<SettingsView>,
) -> Stateful<Div> {
    let solid = |hex: u32| -> Hsla { rgb(hex).into() };
    // Red, yellow, green, cyan, blue, magenta, then the accent.
    let swatches = [1usize, 3, 2, 6, 4, 5]
        .into_iter()
        .map(|i| theme.ansi[i])
        .chain([theme.accent]);
    let sky = theme
        .background
        .as_ref()
        .filter(|b| b.sky.len() > 1)
        .map(|b| (b.sky[0], b.sky[b.sky.len() - 1]));
    let shareable = theme.source == themes::Source::App;
    div()
        .id(("theme-card", index))
        .flex()
        .flex_col()
        .gap_1p5()
        .p_1p5()
        .rounded_xl()
        .border_2()
        .border_color(if selected { ui::accent() } else { ui::border() })
        .when(selected, |d| d.bg(ui::accent().opacity(0.08)))
        .cursor_pointer()
        .hover(|d| d.bg(ui::surface_hover()))
        .on_click(move |_, _, cx| themes::select(index, cx))
        .child(
            v_flex()
                .gap_2()
                .px_2p5()
                .py_2()
                .rounded_lg()
                .bg(solid(theme.bg))
                // An animated theme's card shows its sky.
                .when_some(sky, |d, (top, bottom)| {
                    d.bg(linear_gradient(
                        180.,
                        linear_color_stop(solid(top), 0.),
                        linear_color_stop(solid(bottom), 1.),
                    ))
                })
                .border_1()
                .border_color(solid(theme.border).opacity(0.7))
                .font_family(ui::mono())
                .text_size(ui::code_rems(12.))
                .child(
                    h_flex()
                        .gap_1()
                        .overflow_hidden()
                        .child(div().text_color(solid(theme.accent)).child("❯"))
                        .child(div().text_color(solid(theme.fg)).child("Aa"))
                        .child(div().text_color(solid(theme.ansi[2])).child("ok"))
                        .child(div().text_color(solid(theme.muted)).child("~/src")),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .children(swatches.map(|c| div().size_2().rounded_full().bg(solid(c)))),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .px(px(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(if selected { ui::fg() } else { ui::muted() })
                        .child(theme.name.clone()),
                )
                .when(selected, |d| {
                    d.child(Icon::new(IconName::Check).xsmall().text_color(ui::accent()))
                })
                .when(shareable, |d| {
                    d.child(
                        Button::new(("theme-share", index))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Share2))
                            .tooltip(language::text(cx, "settings.appearance.theme.share"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.share_theme(index, cx);
                            })),
                    )
                }),
        )
}
