# zanagsu patches

The `zanagsu` branch is upstream's `main` plus a small layer of **app
profiles**. Everything new lives in its own files; upstream's files only get
short hooks, each marked `// zanagsu:` (`git grep -n "zanagsu:" -- crates`).
Not related to upstream's `features/profiles` (model routing profiles).

## Profiles

| Profile | Data folder | Agent | New workspace starts with |
| --- | --- | --- | --- |
| `zanagsu` (default) | `~/.local/share/gentle-shell-gpui-zanagsu` | `gentle-shell` | a terminal |
| `raw` | upstream's (`~/.local/share/gentle-shell-gpui`) | `gentle-shell` | the agent, as upstream |

Which one runs: `--profile NAME` > `GSG_PROFILE` > `default` in
`~/.config/gentle-shell-gpui/app-profiles.json` > `zanagsu`. An unknown name
falls through to the next choice. Without the file only the two above exist.
`zanagsu/app-profiles.example.json` shows every field: `data_dir` (`""` =
upstream's), `agent_command` (a name on the PATH or a path; anything but
`gentle-shell` goes in `GENTLE_SHELL_BIN`), `startup_tab`
(`terminal` | `agent` | `claude`) and `env`. A profile named like a built-in
one is laid over it; a new name gets `~/.local/share/gentle-shell-gpui-NAME`.
An explicit `GENTLE_SHELL_GPUI_DATA_DIR` still wins (upstream's isolated
testing).

The data folder belongs to the whole process, so switching profile (the chip
after the workspace name, or "Switch app profile" in ⌘K) opens the app again
with `--profile` and quits this one. Each data folder has its own
`instance.json`, so two profiles never forward to each other.

## Patches (one commit each)

1. **Profile selection** — `features/app_profile/mod.rs` (resolution, the
   file, `apply`, `switch`, tests). Hooks: `features/mod.rs` (module),
   `main.rs` (`app_profile::apply()` before anything reads the data folder),
   `cli.rs` (skip `--profile NAME`).
2. **Claude Code tab + profile chip** — a terminal tab that types `claude`
   once its shell is ready (⌥⌘C / Ctrl+Alt+C, ⌘K); the chip and its menu.
   New files: `features/workspace/app_profile.rs`,
   `features/palette/app_profile.rs`. Hooks: `app/mod.rs` (key binding),
   `palette/mod.rs` (module, two `PaletteAction` variants, the rows),
   `workspace/mod.rs` (module), `workspace/menu.rs` (`open_owned_menu` made
   `pub(super)`), `workspace/overlays.rs` (the two palette actions),
   `workspace/render.rs` (action listener, chip).
3. **Startup tab** — a workspace with no tabs (new, or its last tab closed)
   gets the profile's tab: `workspace/spaces.rs` (`ensure_open`),
   `workspace/panes.rs` (two places), `workspace/tab_panel.rs`.
4. **Claude Code in the + menu** — `workspace/view.rs` (`new_tab_menu`).
5. **Ctrl+C to a terminal** (not in `raw`) — Ctrl+C in an agent that isn't
   working or waiting for an answer, with an empty composer and nothing
   selected, focuses the tab's terminal or splits the agent's pane with one
   in its folder (⌘D's split); otherwise Ctrl+C is untouched. ⌘] / ⌘[ come
   back. New file: `features/session/app_profile.rs` (the condition and its
   test). Hooks: `session/mod.rs` (module), `workspace/render.rs`
   (`capture_key_down`).

## Updating

`sh zanagsu/update.sh`: fetches upstream's `main` over https, rebases
`zanagsu` on it and builds `target/dist/gentle-shell-gpui`. On a conflict it
aborts the rebase; on a failed build it puts the branch back; either way the
previous binary stays and `notify-send` says what broke. It never pushes.

A conflict is almost always one hook line: keep upstream's version, put the
`// zanagsu:` line back where it fits, `git rebase --continue`, then
`cargo clippy --workspace --all-targets --locked -- -D warnings` and
`cargo test --workspace --locked`.
