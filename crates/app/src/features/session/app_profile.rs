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
