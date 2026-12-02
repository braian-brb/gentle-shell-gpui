//! zanagsu: click an image in the conversation (a message's attachment or a
//! tool's screenshot) to see it whole over the pane, on the dimmed scrim.
//! A click anywhere or Esc closes it.

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::shared::ui;

impl SessionView {
    pub(super) fn open_image(&mut self, image: impl Into<ImageSource>, cx: &mut Context<Self>) {
        self.image_preview = Some(image.into());
        cx.notify();
    }

    /// The open image, centered and fitted to the pane, or nothing.
    pub(super) fn render_image_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let image = self.image_preview.clone()?;
        Some(
            div()
                .id("image-preview")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p(rems(24. / 16.))
                .occlude()
                .cursor_pointer()
                .child(ui::scrim("image-preview-scrim"))
                .child(
                    img(image)
                        .max_w_full()
                        .max_h_full()
                        .object_fit(ObjectFit::Contain)
                        .rounded_lg()
                        .shadow_2xl(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.image_preview = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}

/// `el`, opening `image` in the preview when clicked (when there is one
/// and a `view` to show it in).
pub(super) fn preview_on_click(
    el: Div,
    id: impl Into<ElementId>,
    view: Option<WeakEntity<SessionView>>,
    image: Option<Arc<Image>>,
) -> Stateful<Div> {
    el.id(id)
        .when_some(view.zip(image), |el, (view, image)| {
            el.cursor_pointer().on_click(move |_, _, cx| {
                cx.stop_propagation();
                view.update(cx, |this, cx| this.open_image(image.clone(), cx))
                    .ok();
            })
        })
}
