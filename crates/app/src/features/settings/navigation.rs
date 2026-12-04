//! Category navigation for Configuration. Existing settings retain their own
//! state and persistence; this module owns only navigation and search metadata.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use crate::shared::ui::ScrollArea as _;
use crate::shared::{language, ui};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SettingsPage {
    #[default]
    General,
    Appearance,
    Keyboard,
    Agents,
    Models,
    Devices,
    Integrations,
    Notifications,
    Extensions,
    Updates,
    About,
}

impl SettingsPage {
    pub const ALL: [Self; 11] = [
        Self::General,
        Self::Appearance,
        Self::Keyboard,
        Self::Agents,
        Self::Models,
        Self::Devices,
        Self::Integrations,
        Self::Notifications,
        Self::Extensions,
        Self::Updates,
        Self::About,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::General => "settings-nav-general",
            Self::Appearance => "settings-nav-appearance",
            Self::Keyboard => "settings-nav-keyboard",
            Self::Agents => "settings-nav-agents",
            Self::Models => "settings-nav-models",
            Self::Devices => "settings-nav-devices",
            Self::Integrations => "settings-nav-integrations",
            Self::Notifications => "settings-nav-notifications",
            Self::Updates => "settings-nav-updates",
            Self::Extensions => "settings-nav-extensions",
            Self::About => "settings-nav-about",
        }
    }

    /// The catalog key of the category's title.
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "settings.nav.general",
            Self::Appearance => "settings.nav.appearance",
            Self::Keyboard => "settings.nav.keyboard",
            Self::Agents => "settings.nav.agents",
            Self::Models => "settings.nav.models",
            Self::Devices => "settings.nav.devices",
            Self::Integrations => "settings.nav.integrations",
            Self::Notifications => "settings.nav.notifications",
            Self::Updates => "settings.nav.updates",
            Self::Extensions => "settings.nav.extensions",
            Self::About => "settings.nav.about",
        }
    }

    /// The catalog key of the category's one-line description.
    pub fn description(self) -> &'static str {
        match self {
            Self::General => "settings.nav.general.description",
            Self::Appearance => "settings.nav.appearance.description",
            Self::Keyboard => "settings.nav.keyboard.description",
            Self::Agents => "settings.nav.agents.description",
            Self::Models => "settings.nav.models.description",
            Self::Devices => "settings.nav.devices.description",
            Self::Integrations => "settings.nav.integrations.description",
            Self::Notifications => "settings.nav.notifications.description",
            Self::Updates => "settings.nav.updates.description",
            Self::Extensions => "settings.nav.extensions.description",
            Self::About => "settings.nav.about.description",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Appearance => IconName::Sparkles,
            Self::Keyboard => IconName::Keyboard,
            Self::Agents => IconName::ShieldCheck,
            Self::Models => IconName::Cpu,
            Self::Devices => IconName::Smartphone,
            Self::Integrations => IconName::Bot,
            Self::Notifications => IconName::Bell,
            Self::Updates => IconName::RefreshCw,
            Self::Extensions => IconName::Layers,
            Self::About => IconName::Info,
        }
    }

    /// Search covers the visible category and commonly used setting names.
    /// It only locates a page; it never changes a setting or its storage.
    fn keywords(self) -> &'static str {
        match self {
            Self::General => {
                "home setup requirements agent directory configuration launcher path environment initial diagnostics performance cpu memory slow record recording report bug feedback backend wsl linux distro remote vm orbstack lima docker container where agents run status doctor dev binary assets routing workspace workspaces close closing last tab keep ask"
            }
            Self::Appearance => {
                "theme color dark light import share transparency window opacity blur glass contrast readable readability accessibility interface zoom size font fonts family typeface nerd monospace code scene motion decorations wallpaper background picture animated library terminal banner rose text layout presets minimal expanded custom tools title bar reorder tabs vertical horizontal placement sidebar panels icon rail files expand compact hidden show hide visibility typing kisses hearts particles panel borders border outline edge lines composer input style card bar prompt pill soft task tasks todo todos list checklist plan island chip line panel card corner drawer progress ring tab notices toasts"
            }
            Self::Keyboard => {
                "keyboard shortcuts shortcut keys keymap keybindings key bindings hotkeys commands leader ctrl space reload vim keys navigation lists changes change rebind unbind reset actions"
            }
            Self::Agents => {
                "background subagents gentle ai persona permissions helpers agent ui generative proactive when asked"
            }
            Self::Models => {
                "model models provider providers thinking effort profile profiles routing default scoped sign-ins authentication claude bridge pro max code manage"
            }
            Self::Devices => {
                "devices device discovery phone android emulator ios simulator switches node ffmpeg sdk agent access browser browsers web page pages link links url open external default system safari chrome chromium canary arc dia firefox zen librewolf brave edge opera vivaldi orion inside app"
            }
            Self::Integrations => {
                "mcp servers maestro ui testing music gentle stream player instruments soundfont external tools integrations"
            }
            Self::Notifications => {
                "notification notifications sounds alert alerts toggle status turn ended needs you context threshold water hydration reminder frequency preview"
            }
            Self::Updates => {
                "update upgrade versions app gentle shell engram release install notes changelog history what's new check github restart desktop rpc"
            }
            Self::Extensions => {
                "package packages extension extensions install remove npm git local updates version management advanced"
            }
            Self::About => {
                "about credits authors contributors thanks people license licenses mit third-party third party open source repository repo github issues bug feedback"
            }
        }
    }

    /// `text` is the interface language's text for a key, so a category is
    /// found by its title and description in the language it is drawn in, and
    /// by the names people use for it.
    pub fn matches_query(self, query: &str, text: &dyn Fn(&'static str) -> String) -> bool {
        let searchable = format!(
            "{} {} {}",
            text(self.label()),
            text(self.description()),
            self.keywords()
        )
        .to_lowercase();

        query
            .split_whitespace()
            .all(|word| searchable.contains(&word.to_lowercase()))
    }
}

fn search_field(filter: &Entity<InputState>, query: &str, cx: &mut Context<SettingsView>) -> Div {
    ui::field()
        .w_full()
        .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(filter).appearance(false).small()),
        )
        .when(!query.is_empty(), |field| {
            field.child(
                Button::new("settings-search-clear")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .tooltip(language::text(cx, "settings.nav.search_clear"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings_search.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                        });
                        cx.notify();
                    })),
            )
        })
}

fn navigation_items(selected: SettingsPage, query: &str, cx: &mut Context<SettingsView>) -> Div {
    let text = |key: &'static str| language::text(cx, key);
    let matches: Vec<_> = SettingsPage::ALL
        .into_iter()
        .filter(|page| page.matches_query(query, &text))
        .collect();

    v_flex()
        .gap_1()
        .when(matches.is_empty(), |list| {
            list.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.nav.no_match")),
            )
        })
        .children(matches.into_iter().map(|page| {
            let active = page == selected;
            div()
                .id(page.id())
                .w_full()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(ui::surface_hover()))
                .when(active, |row| row.bg(ui::accent().opacity(0.12)))
                .on_click(cx.listener(move |this, _, _, cx| this.navigate_to(page, cx)))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_2()
                        .child(
                            div()
                                .w(rems(3. / 16.))
                                .h(rems(20. / 16.))
                                .rounded_full()
                                .bg(if active {
                                    ui::accent()
                                } else {
                                    gpui_kit::transparent_black()
                                }),
                        )
                        .child(Icon::new(page.icon()).small().text_color(if active {
                            ui::accent()
                        } else {
                            ui::muted()
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .text_color(if active { ui::fg() } else { ui::muted() })
                                .when(active, |title| title.font_weight(FontWeight::SEMIBOLD))
                                .child(language::text(cx, page.label())),
                        ),
                )
        }))
}

/// Persistent desktop navigation with inline search.
pub(super) fn sidebar(
    selected: SettingsPage,
    filter: &Entity<InputState>,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let query = filter.read(cx).value().to_string();

    v_flex()
        .id("settings-navigation")
        .w(rems(220. / 16.))
        .h_full()
        .flex_shrink_0()
        .min_h_0()
        .bg(ui::surface())
        .child(
            v_flex()
                .px_3()
                .pt_4()
                .pb_3()
                .gap_2()
                .child(ui::section_label(language::text(
                    cx,
                    "settings.nav.categories",
                )))
                .child(search_field(filter, &query, cx)),
        )
        .child(
            v_flex()
                .id("settings-navigation-scroll")
                .flex_1()
                .min_h_0()
                .scroll_y()
                .px_2()
                .pb_2()
                .child(navigation_items(selected, &query, cx)),
        )
}

/// When the window is narrow, replace the left rail with an inline selector.
/// The same search field and navigation actions are reused in both layouts.
pub(super) fn compact(
    selected: SettingsPage,
    filter: &Entity<InputState>,
    expanded: bool,
    cx: &mut Context<SettingsView>,
) -> Div {
    let query = filter.read(cx).value().to_string();

    v_flex()
        .gap_2()
        .px_3()
        .pt_3()
        .pb_2()
        .child(
            Button::new("settings-compact-picker")
                .ghost()
                .small()
                .icon(Icon::new(IconName::ChevronDown))
                .label(format!(
                    "{}: {}",
                    language::text(cx, "settings.nav.category"),
                    language::text(cx, selected.label())
                ))
                .tooltip(language::text(cx, "settings.nav.choose_category"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.compact_categories_open = !this.compact_categories_open;
                    cx.notify();
                })),
        )
        .when(expanded, |panel| {
            panel.child(search_field(filter, &query, cx)).child(
                div()
                    .id("settings-compact-scroll")
                    .max_h(rems(260. / 16.))
                    .scroll_y()
                    .child(navigation_items(selected, &query, cx)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::SettingsPage;

    /// The text every category is drawn with in English: what the search sees
    /// when the interface language is the default one.
    fn english() -> impl Fn(&'static str) -> String {
        let catalog = gentle_core::locale::Catalog::builtin();
        move |key| catalog.text("en", key).to_string()
    }

    #[test]
    fn categories_have_unique_ids_and_a_title_and_description_in_every_language() {
        let mut ids = std::collections::HashSet::new();
        let catalog = gentle_core::locale::Catalog::builtin();

        for page in SettingsPage::ALL {
            assert!(ids.insert(page.id()), "duplicate settings page id");
            for key in [page.label(), page.description()] {
                assert!(!key.is_empty(), "settings page without text key");
                for language in ["en", "es"] {
                    assert_ne!(
                        catalog.text(language, key),
                        key,
                        "`{key}` has no `{language}` text"
                    );
                }
            }
        }
        assert_eq!(ids.len(), 11);
        assert_eq!(SettingsPage::ALL[2], SettingsPage::Keyboard);
        assert_eq!(SettingsPage::ALL[8], SettingsPage::Extensions);
        assert_eq!(SettingsPage::ALL[9], SettingsPage::Updates);
        assert_eq!(SettingsPage::ALL[10], SettingsPage::About);
        assert!(SettingsPage::Keyboard.matches_query("hotkeys", &english()));
    }

    #[test]
    fn searching_for_credits_or_licenses_lands_on_about() {
        for query in ["about", "credits", "contributors", "license", "third-party"] {
            let first = SettingsPage::ALL
                .into_iter()
                .find(|page| page.matches_query(query, &english()));
            assert_eq!(first, Some(SettingsPage::About), "{query:?}");
        }
    }

    #[test]
    fn every_category_can_be_found_by_its_display_name() {
        for page in SettingsPage::ALL {
            let label = english()(page.label());
            assert!(
                page.matches_query(&label, &english()),
                "{label} must remain discoverable"
            );
            assert!(
                page.matches_query(&label.to_ascii_uppercase(), &english()),
                "{label} must match case-insensitively"
            );
        }
    }

    #[test]
    fn search_requires_all_terms_and_ignores_whitespace_and_case() {
        let text = english();
        assert!(SettingsPage::Appearance.matches_query("  ThEmE   WINDOW  ", &text));
        assert!(SettingsPage::Notifications.matches_query("HYDRATION water", &text));
        assert!(SettingsPage::Models.matches_query("thinking provider", &text));
        assert!(!SettingsPage::Appearance.matches_query("theme no-such-option", &text));
        assert!(!SettingsPage::Extensions.matches_query("theme", &text));
        assert!(!SettingsPage::Appearance.matches_query("vim keys", &text));
        assert!(!SettingsPage::Appearance.matches_query("keymap", &text));
        assert!(!SettingsPage::General.matches_query("this-setting-does-not-exist", &text));

        // Empty search returns all categories, so clearing it restores the rail.
        for page in SettingsPage::ALL {
            assert!(page.matches_query("", &text));
            assert!(page.matches_query("  \t ", &text));
        }
    }

    #[test]
    fn moved_settings_are_discoverable_in_their_new_categories() {
        let text = english();
        let locations = [
            ("water reminder", SettingsPage::Notifications),
            ("hydration", SettingsPage::Notifications),
            ("claude bridge", SettingsPage::Models),
            ("profiles", SettingsPage::Models),
            ("manage profiles", SettingsPage::Models),
            ("mcp servers", SettingsPage::Integrations),
            ("maestro", SettingsPage::Integrations),
            ("terminal theme", SettingsPage::Appearance),
            ("banner", SettingsPage::Appearance),
            ("scene motion", SettingsPage::Appearance),
            ("theme decorations", SettingsPage::Appearance),
            ("ffmpeg", SettingsPage::Devices),
            ("agent ui", SettingsPage::Agents),
            ("packages npm", SettingsPage::Extensions),
            ("engram", SettingsPage::Updates),
            ("vim keys", SettingsPage::Keyboard),
            ("keymap", SettingsPage::Keyboard),
            ("leader", SettingsPage::Keyboard),
        ];
        for (query, owner) in locations {
            assert!(
                owner.matches_query(query, &text),
                "{query:?} must locate {}",
                text(owner.label())
            );
        }
        assert!(!SettingsPage::Agents.matches_query("hydration", &text));
        assert!(!SettingsPage::Integrations.matches_query("claude bridge", &text));
        assert!(!SettingsPage::Extensions.matches_query("theme", &text));
    }

    #[test]
    fn search_finds_options_by_category_and_setting_name() {
        let text = english();
        for term in ["tabs", "vertical", "horizontal", "placement"] {
            assert!(SettingsPage::Appearance.matches_query(term, &text));
        }
        for term in ["panels", "sidebar", "files", "icon rail", "compact"] {
            assert!(SettingsPage::Appearance.matches_query(term, &text));
        }
        assert!(SettingsPage::Appearance.matches_query("window transparency", &text));
        for term in ["blur", "opacity", "contrast"] {
            assert!(SettingsPage::Appearance.matches_query(term, &text));
        }
        assert!(SettingsPage::Appearance.matches_query("THEME", &text));
        assert!(SettingsPage::Models.matches_query("claude bridge", &text));
        assert!(SettingsPage::Extensions.matches_query("install npm", &text));
        assert!(SettingsPage::Updates.matches_query("engram version", &text));
        assert!(SettingsPage::General.matches_query("setup", &text));
        assert!(!SettingsPage::Devices.matches_query("theme", &text));
        assert!(
            SettingsPage::ALL
                .iter()
                .all(|page| page.matches_query("  ", &text))
        );
    }

    #[test]
    fn the_browser_choice_is_found_under_devices_first() {
        for query in ["browser", "open pages", "firefox", "inside app", "safari"] {
            let first = SettingsPage::ALL
                .into_iter()
                .find(|page| page.matches_query(query, &english()));
            assert_eq!(first, Some(SettingsPage::Devices), "{query:?}");
        }
    }
}
