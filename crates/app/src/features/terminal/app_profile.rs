//! zanagsu: what Ctrl+C on an agent asks a terminal before jumping to it,
//! and the folder its shell is in (ZANAGSU.md).

use std::path::PathBuf;

use crate::platform::shell_idle::ShellIdle;

use super::TerminalView;

impl TerminalView {
    /// The shell waits at its prompt: a Ctrl+C that lands here interrupts
    /// nothing.
    pub fn quiet(&self) -> bool {
        !self.exited && self.shell_idle.as_ref().is_some_and(ShellIdle::idle)
    }

    /// The folder the shell is in now (`cd` included), from `/proc`; `None`
    /// off Linux, for a backend's shell or a PTY that didn't start.
    pub fn live_cwd(&self) -> Option<PathBuf> {
        let pid = self.shell_idle.as_ref()?.pid();
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
}
