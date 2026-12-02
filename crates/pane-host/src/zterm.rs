//! `zterm` as a [`PaneHost`]: its CLI, and nothing of zterm anywhere else.
//!
//! The commands are `zterm ls`, `zterm events`, `zterm send`, `zterm keys`,
//! `zterm answer`, `zterm pane-attach`, `zterm tab new`, `zterm space new` and
//! `zterm close` (`zterm --skill` has the shape). The session's `--session`
//! is only passed when it is not the default one, like zterm's own ctl.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Result, anyhow};

use crate::{EventStream, PaneHost, PaneInfo, draft_from_screen, parse_panes};

pub const KIND: &str = "zterm";
/// The session used when a profile names none.
pub const DEFAULT_SESSION: &str = "default";
/// How many times a draft is cleared before the push gives up: Claude Code's
/// own key clears one row of a wrapped draft per press.
const CLEAR_PRESSES: usize = 4;
const CLEAR_ROUNDS: usize = 2;

pub struct ZtermHost {
    bin: String,
    session: String,
}

impl ZtermHost {
    /// The session, with zterm found the way the desktop finds it.
    pub fn new(session: &str) -> Self {
        Self::with_bin(bin(), session)
    }

    /// A given zterm, for a host that is not this computer's (`ZTERM_BIN`,
    /// a test's fake).
    pub fn with_bin(bin: impl Into<String>, session: &str) -> Self {
        Self {
            bin: bin.into(),
            session: session.to_string(),
        }
    }

    /// One zterm command, its session included.
    fn argv(&self, args: &[&str]) -> Vec<String> {
        let mut argv = vec![self.bin.clone()];
        argv.extend(args.iter().map(|arg| arg.to_string()));
        if self.session != DEFAULT_SESSION {
            argv.push("--session".to_string());
            argv.push(self.session.clone());
        }
        argv
    }

    /// Run a command and hand back its stdout; the failure names what zterm
    /// said.
    fn output(&self, args: &[&str]) -> Result<String> {
        let argv = self.argv(args);
        let output = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let said = match said.is_empty() {
                true => format!("`{}` exited with {}", argv.join(" "), output.status),
                false => said,
            };
            return Err(anyhow!("{said}"));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// The draft in `pane`'s input box, with the read's own failure kept:
    /// [`PaneHost::draft`] has no room for it.
    fn screen_draft(&self, pane: u64) -> Result<Option<String>> {
        let pane = pane.to_string();
        let screen = self.output(&["read", pane.as_str(), "--visible"])?;
        Ok(draft_from_screen(&screen))
    }
}

impl PaneHost for ZtermHost {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn session(&self) -> &str {
        &self.session
    }

    fn list(&self) -> Result<Vec<PaneInfo>> {
        // Every pane, shells too: the rail mirrors all of zterm's spaces
        // (`--agents` keeps only the panes an agent runs in).
        let argv = self.argv(&["ls"]);
        let output = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
        let panes = parse_panes(&String::from_utf8_lossy(&output.stdout));
        if panes.is_empty() {
            return Err(anyhow!("no {KIND} session {}", self.session));
        }
        Ok(panes)
    }

    fn events(&self, panes: &[u64]) -> Result<EventStream> {
        let listed = panes
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut args: Vec<&str> = vec!["events"];
        // zanagsu: `--agents` drops the `close` of a pane (it carries no
        // agent), so a bridge following given panes never saw them go.
        if listed.is_empty() {
            args.push("--agents");
        } else {
            args.push("--pane");
            args.push(&listed);
        }
        let argv = self.argv(&args);
        let mut child = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("{} gave no events", argv[0]))?;
        Ok(EventStream::from_parts(child, stdout))
    }

    fn send(&self, pane: u64, text: &str, submit: bool) -> Result<()> {
        let pane = pane.to_string();
        let mut args = vec!["send", pane.as_str(), text];
        if submit {
            args.push("--submit");
        }
        self.output(&args).map(|_| ())
    }

    fn keys(&self, pane: u64, keys: &[&str]) -> Result<()> {
        let pane = pane.to_string();
        let mut args = vec!["keys", pane.as_str()];
        args.extend(keys.iter().copied());
        self.output(&args).map(|_| ())
    }

    fn answer(&self, pane: u64, choice: Option<&str>, text: Option<&str>) -> Result<()> {
        let pane = pane.to_string();
        let mut args = vec!["answer", pane.as_str()];
        args.extend(choice);
        if let Some(text) = text {
            args.push("--text");
            args.push(text);
        }
        self.output(&args).map(|_| ())
    }

    fn draft(&self, pane: u64) -> Option<String> {
        self.screen_draft(pane).ok().flatten()
    }

    fn set_draft(&self, pane: u64, text: &str) -> Result<()> {
        match self.screen_draft(pane)? {
            Some(draft) if draft == text => return Ok(()),
            Some(_) => {}
            // Not the box on screen (a dialog, the welcome): typing there would
            // land somewhere else.
            None => return Err(anyhow!("zterm pane {pane} shows no input box; nothing was typed")),
        }
        let number = pane.to_string();
        // Claude Code's own key for the box, a press per row of a wrapped
        // draft. The box is read again after the presses, never assumed empty.
        for _ in 0..CLEAR_ROUNDS {
            let mut args = vec!["keys", number.as_str()];
            args.extend(std::iter::repeat_n("ctrl+u", CLEAR_PRESSES));
            self.output(&args)?;
            if self.screen_draft(pane)?.as_deref() == Some("") {
                break;
            }
        }
        if self.screen_draft(pane)?.as_deref() != Some("") {
            return Err(anyhow!(
                "zterm pane {number} did not clear its draft; nothing was typed"
            ));
        }
        // Typed into the box, not submitted: no Enter ever comes from here.
        if !text.is_empty() {
            self.send(pane, text, false)?;
        }
        Ok(())
    }

    fn attach_command(&self, pane: u64) -> Vec<String> {
        let pane = pane.to_string();
        self.argv(&["pane-attach", pane.as_str()])
    }

    fn create_tab(&self, space: Option<u64>, cwd: &str) -> Result<()> {
        let mut args = vec!["tab".to_string(), "new".to_string()];
        if let Some(space) = space {
            args.push("--space".to_string());
            args.push(space.to_string());
        }
        args.push("--cwd".to_string());
        args.push(cwd.to_string());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.output(&args).map(|_| ())
    }

    fn create_space(&self, cwd: &str) -> Result<()> {
        self.output(&["space", "new", "--cwd", cwd]).map(|_| ())
    }

    fn close(&self, pane: u64) -> Result<()> {
        let pane = pane.to_string();
        self.output(&["close", pane.as_str()]).map(|_| ())
    }
}

/// The zterm program: `$ZTERM_BIN`, else `~/.local/bin/zterm` (an app started
/// from the compositor has no `~/.local/bin` on its PATH), else `zterm`.
pub fn bin() -> String {
    if let Some(bin) = std::env::var_os("ZTERM_BIN").filter(|bin| !bin.is_empty()) {
        return bin.to_string_lossy().into_owned();
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin/zterm");
        if local.is_file() {
            return local.to_string_lossy().into_owned();
        }
    }
    KIND.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_rides_on_every_command_except_the_default_one() {
        let host = ZtermHost::with_bin("/bin/zterm", "work");
        assert_eq!(
            host.argv(&["pane-attach", "7"]),
            vec!["/bin/zterm", "pane-attach", "7", "--session", "work"]
        );
        let host = ZtermHost::with_bin("/bin/zterm", DEFAULT_SESSION);
        assert_eq!(host.argv(&["close", "7"]), vec!["/bin/zterm", "close", "7"]);
    }
}
