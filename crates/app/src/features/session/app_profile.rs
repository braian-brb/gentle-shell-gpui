//! zanagsu: what the workspace asks an agent before Ctrl+C jumps to a
//! terminal (ZANAGSU.md).

use gpui_kit::App;

use super::SessionView;

impl SessionView {
    /// The agent is quiet (not working, nothing waiting for an answer) and
    /// its composer is empty.
    pub fn quiet_and_empty(&self, cx: &App) -> bool {
        quiet_and_empty(
            self.busy(),
            self.needs_you(),
            self.composer.read(cx).value().is_empty(),
        )
    }
}

fn quiet_and_empty(busy: bool, needs_you: bool, composer_empty: bool) -> bool {
    !busy && !needs_you && composer_empty
}

#[cfg(test)]
mod tests {
    use super::quiet_and_empty;

    #[test]
    fn only_a_quiet_agent_with_an_empty_composer() {
        assert!(quiet_and_empty(false, false, true));
        assert!(!quiet_and_empty(true, false, true));
        assert!(!quiet_and_empty(false, true, true));
        assert!(!quiet_and_empty(false, false, false));
    }
}

/// Off macOS Ctrl+C is bound to Copy and bindings run before key listeners,
/// so the workspace takes Copy in the capture phase: it must reach there
/// with an empty composer focused.
#[cfg(all(test, not(target_os = "macos")))]
mod ctrl_c_tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::base::input::Copy;
    use gpui_kit::component::input::{Textarea, TextareaState};
    use gpui_kit::{
        AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
        ParentElement as _, Render, Styled as _, TestAppContext, Window, div,
    };

    struct Composer {
        input: Entity<TextareaState>,
        copies: Rc<Cell<u32>>,
    }

    impl Render for Composer {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let copies = self.copies.clone();
            div()
                .size_full()
                .capture_action(move |_: &Copy, _, _| copies.set(copies.get() + 1))
                .child(Textarea::new(&self.input))
        }
    }

    #[gpui::test]
    fn ctrl_c_in_an_empty_composer_reaches_the_capture_phase(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let copies = Rc::new(Cell::new(0));
        let seen = copies.clone();
        let (root, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| TextareaState::new(window, cx));
            let view = cx.new(|_| Composer {
                input,
                copies: seen,
            });
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = root.read_with(cx, |root, _| {
            root.view().clone().downcast::<Composer>().unwrap()
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let input = view.read(cx).input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-c");
        cx.run_until_parked();
        assert_eq!(copies.get(), 1);
    }
}
