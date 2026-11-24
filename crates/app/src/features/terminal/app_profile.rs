//! zanagsu: what Ctrl+C on an agent asks a terminal before jumping to it
//! (ZANAGSU.md).

use crate::platform::shell_idle::ShellIdle;

use super::TerminalView;

impl TerminalView {
    /// The shell waits at its prompt: a Ctrl+C that lands here interrupts
    /// nothing.
    pub fn quiet(&self) -> bool {
        !self.exited && self.shell_idle.as_ref().is_some_and(ShellIdle::idle)
    }
}
