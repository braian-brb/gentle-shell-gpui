//! The reloadable UI: `hot_ui_mount` builds the root view the base shows.
use hot_gpui::gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, div, px, rgb,
};

/// Changed by the e2e test before a rebuild; shown in the window and its title.
pub const TEXT: &str = match option_env!("HOT_UI_TEXT") {
    Some(t) => t,
    None => "hot-ui v1",
};

struct Root;

impl Render for Root {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgb(0x203040))
            .text_color(rgb(0xffffff))
            .text_size(px(48.))
            .child(TEXT)
    }
}

/// Called by the base on load and on every reload, inside the same window.
/// Rust ABI on purpose: base and UI share the same compiler and GPUI build
/// (a different `libhot_gpui.so` would not even resolve its symbols).
#[unsafe(no_mangle)]
pub fn hot_ui_mount(window: &mut Window, cx: &mut App) -> AnyView {
    window.set_window_title(TEXT);
    cx.new(|_| Root).into()
}
