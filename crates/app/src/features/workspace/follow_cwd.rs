//! zanagsu: the Files sidebar follows the focused terminal (ZANAGSU.md), like
//! zterm's explorer. Once a second the focused pane's folder (a terminal's
//! shell after its `cd`s, an agent's own folder) gives the project it is in:
//! the closest folder above with a `.git`, else the folder itself. When that
//! project changes the workspace re-roots there ([`Workspace::set_root`]: the
//! sidebar and new tabs). Only a change re-roots, so a folder picked by hand
//! stays until the focused pane moves. Not in `raw`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::features::app_profile;
use crate::features::terminal::TerminalView;

impl Workspace {
    pub(super) fn follow_cwd(&self, cx: &mut Context<Self>) {
        if app_profile::active().name == app_profile::RAW {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut followed = None;
            let mut looked: Option<(PathBuf, PathBuf)> = None;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    this.follow_focused(&mut followed, &mut looked, cx)
                }) else {
                    break;
                };
            }
        })
        .detach();
    }

    /// Re-root on the focused pane's project when it differs from the one
    /// `followed` last time. zanagsu (#97): the first look only notes it: the
    /// root the workspace starts with is the one it saved (after a reload, the
    /// folder picked by hand in Files), kept until the focused pane moves.
    fn follow_focused(
        &mut self,
        followed: &mut Option<PathBuf>,
        looked: &mut Option<(PathBuf, PathBuf)>,
        cx: &mut Context<Self>,
    ) {
        // zanagsu (#17): nobody sees the sidebar of a hidden window; the
        // first second after it shows again catches up.
        if self.window_hidden {
            return;
        }
        let Some(pane) = self.focused_pane().and_then(|id| self.panes.get(&id)) else {
            return;
        };
        let dir = pane
            .item
            .view
            .clone()
            .downcast::<TerminalView>()
            .ok()
            .and_then(|terminal| terminal.read(cx).live_cwd())
            .unwrap_or_else(|| self.pane_cwd(pane, cx));
        // zanagsu (#17): the folder the pane was in last second gives the
        // same project: the walk up looking for `.git` runs on a move only.
        let root = match looked {
            Some((was, root)) if *was == dir => root.clone(),
            _ => {
                let root = project_root(&dir);
                *looked = Some((dir, root.clone()));
                root
            }
        };
        if followed.as_ref() == Some(&root) {
            return;
        }
        if followed.replace(root.clone()).is_none() {
            return;
        }
        self.set_root(root, cx);
    }
}

/// The closest folder at or above `dir` with a `.git`, else `dir` (zterm's).
fn project_root(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|p| p.join(".git").exists())
        .unwrap_or(dir)
        .to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::project_root;

    #[test]
    fn project_root_is_the_git_folder_above() {
        let dir = std::env::temp_dir().join(format!("gsg-follow-{}", std::process::id()));
        let deep = dir.join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(project_root(&deep), deep);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(project_root(&deep), dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
