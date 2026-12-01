# zanagsu patches

The `zanagsu` branch is upstream's `main` plus a small layer of **app
profiles**. Everything new lives in its own files; upstream's files only get
short hooks, each marked `// zanagsu:` (`git grep -n "zanagsu:" -- crates`).
Not related to upstream's `features/profiles` (model routing profiles).

## Profiles

| Profile | Data folder | Agent | New workspace starts with |
| --- | --- | --- | --- |
| `zanagsu` (default) | `~/.local/share/gentle-shell-gpui-zanagsu` | `gentle-shell` | a terminal |
| `claude` | `~/.local/share/gentle-shell-gpui-claude` | `gsg-claude-direct` | the agent, talking to Claude Code |
| `raw` | upstream's (`~/.local/share/gentle-shell-gpui`) | `gentle-shell` | the agent, as upstream |

Which one runs: `--profile NAME` > `GSG_PROFILE` > `default` in
`~/.config/gentle-shell-gpui/app-profiles.json` > `zanagsu`. An unknown name
falls through to the next choice. Without the file only the three above exist.
`zanagsu/app-profiles.example.json` shows every field: `data_dir` (`""` =
upstream's), `agent_command` (a name on the PATH or a path; anything but
`gentle-shell` goes in `GENTLE_SHELL_BIN`), `agent_kind` (`pi`, the default, or
`claude`), `startup_tab`
(`terminal` | `agent` | `claude`), `frame` (`flat` | `cards`) and `env`. A profile named like a built-in
one is laid over it; a new name gets `~/.local/share/gentle-shell-gpui-NAME`.
An explicit `GENTLE_SHELL_GPUI_DATA_DIR` still wins (upstream's isolated
testing). What a profile sets is listed in `GSG_PROFILE_SET`: an app started
from one of the app's terminals drops those inherited values before choosing
its own profile, so `--profile raw` there doesn't forward to the zanagsu
instance. An `env` entry that is empty, has `=` or NUL is skipped with a
warning.

The data folder belongs to the whole process, so switching profile (the chip
after the workspace name, or "Switch app profile" in ⌘K) opens the app again
with `--profile` (dropping Linux's ` (deleted)` from a replaced binary) and
quits this one once the new app is still running a second later. Each data
folder has its own `instance.json`, so two profiles never forward to each
other; a profile with this same folder only gets a notice.

The `claude` profile is Claude Code straight from the app: instead of
`gentle-shell` (Pi) its agent is `gsg-claude-direct`, a small stdio bridge in
`crates/claude-direct` that speaks Claude Code's own RPC. `agent_kind: claude`
is what tells the crates below the app to leave Pi behind: no
`--append-system-prompt` or `--extension` arguments, no `--version` probe of
the launcher, no Pi setup or provider checks. It keeps its own data folder,
starts on the agent tab and uses the flat frame, like `zanagsu`. Pick it with
`--profile claude`, the chip after the workspace name, or "Switch app
profile" in ⌘K.

Upstream's self-update would install the official release over the patched
build: here the update pill and Install point at `zanagsu/update.sh`
instead (`app_profile::PATCHED_BUILD`).

## Patches (one commit each)

1. **Profile selection** — `features/app_profile/mod.rs` (resolution, the
   file, `apply`, `switch`, tests). Hooks: `features/mod.rs` (module),
   `main.rs` (`app_profile::apply()` before anything reads the data folder),
   `cli.rs` (skip `--profile NAME` and `--profile=NAME`).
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
   `workspace/panes.rs` (three places), `workspace/tab_panel.rs`.
4. **Claude Code in the + menu** — `workspace/view.rs` (`new_tab_menu`).
5. **Ctrl+C to a terminal** (not in `raw`) — Ctrl+C in an agent that isn't
   working or waiting for an answer, with an empty composer and nothing
   selected, focuses the tab's terminal if its shell is quiet, or splits the
   agent's pane with a new one in its folder (⌘D's split); a held Ctrl+C
   doesn't jump; otherwise Ctrl+C is untouched (upstream's double Ctrl+C in a
   terminal too). ⌘] / ⌘[ come back. Off macOS Ctrl+C is bound to Copy and
   bindings run before key listeners, so the jump takes Copy in the capture
   phase and lets it through otherwise; macOS goes through the key listener.
   New files: `features/session/app_profile.rs` (the condition, a headless
   test of Ctrl+C in an empty composer), `features/terminal/app_profile.rs`
   (a quiet shell). Hooks: `session/mod.rs`, `terminal/mod.rs` (modules),
   `workspace/render.rs` (end of the action chain: `capture_action`,
   `capture_key_down`).
6. **No upstream self-update** — `app_update/mod.rs`: `install` stops with
   the hint, the pill's tooltip shows it.
7. **zterm's keys** (not in `raw`, not on macOS) — zterm's Alt layout on top
   of upstream's keys: Alt+U I O J K L M , . workspace 1..9, Alt+D / Alt+E
   next / previous agent as the compact rail lists them (crossing
   workspaces; a folded or empty workspace is one stop), Alt+C new
   workspace with a terminal, Alt+A terminal ↔ agent with only that one
   filling the tab (the other one stays alive behind it, and Alt+A brings
   it back the same way; the other kind is looked for in this tab, then in
   the workspace's tabs, else a split), Alt+1..9 tab N, Alt+F / Alt+S
   next / previous tab,
   Alt+V split, Alt+X close the pane, and the rest listed at the top of
   `features/workspace/zterm_keys.rs` (new file: actions, bindings,
   listeners). Moving between workspaces with them clears the groups opened
   or closed by hand, so the vertical sidebar shows the current one. Hooks:
   `workspace/mod.rs` (module; the `zoom` field, one pane filling the shown
   tab, not saved), `app/mod.rs` (`bind_keys`), `workspace/render.rs`
   (`.map(zterm_key_listeners)` after the Ctrl+C listeners),
   `workspace/view.rs` (`render_body` draws that pane alone), `panes.rs`
   (activating another tab, a split and an opening preview drop it),
   `workspace/spaces.rs`: deleting a workspace (Alt+W, menu, palette) skips
   the alert like zterm, and every delete hands focus to the shown
   workspace afterwards (the alert gave it back to the deleted pane, which
   left the window with no keys).
8. **Flat frame** — the profile's `frame`: `flat` (zanagsu's default) drops
   upstream's rounded cards and the gaps around them, so panes reach the
   window's edges and the sidebars sit behind a 1 px line, like zterm;
   `cards` (raw's) is upstream's look. `app_profile::flat()` in four
   additive `.when(...)` hooks, after upstream's styles: `workspace/render.rs`
   (the content row's padding and gap, the tab sidebar, the Files sidebar)
   and `workspace/view.rs` (a pane's corners).
   It also lets the conversation and the composer use the whole pane
   (`session/view.rs`, `session/view/composer.rs`: `max_w_full` after
   upstream's 760 / 720 px).
9. **zterm's rail** — with the flat frame and the tabs on top, a 34 px
   column at the left: each workspace by its number with its activity dot
   (a click goes there, like Alt+U I O …), and under the shown one its tabs
   as kind icons in their state's colour (they act like the sidebar's rows).
   New file `workspace/sidebars/zterm_rail.rs`. Hooks: `sidebars/mod.rs`
   (module), `workspace/render.rs` (after the flat frame's hook).
10. **The Files sidebar follows the terminal** (not in `raw`) — like zterm's
   explorer: once a second the focused pane's folder (a terminal's shell
   after its `cd`s, read from `/proc/<pid>/cwd`, so Linux only; an agent's
   own folder) gives its project, the closest folder above with a `.git`
   or the folder itself, and when that changes the workspace re-roots there
   (`set_root`: the sidebar and new tabs). Only a change re-roots, so a
   folder picked by hand stays until the focused pane moves. New file
   `workspace/follow_cwd.rs`; `terminal/app_profile.rs` gets `live_cwd`.
   Hooks: `workspace/mod.rs` (module, `this.follow_cwd(cx)` after the
   struct is built), `platform/shell_idle.rs` (`pid`).
11. **Image preview** — clicking a message's image or a tool's screenshot
   shows it whole over the pane, on the scrim; a click or Esc closes it.
   Not gated: nothing changes until a click. New file
   `session/view/image_preview.rs`. Hooks: `session/mod.rs` (field, its
   default, first arm of `abort`), `session/view.rs` (module, the tool
   screenshots, `user_bubble`'s `preview` param and its callers, the
   overlay after `render_pinned`). Images inside answers' Markdown: pending.
12. **An inherited Engram decision is dropped** — an app started from one of
   its own agents (a terminal running a session, `zanagsu/update.sh`, or a
   relaunch script an agent wrote) inherits the Engram variables Shell set for
   that child: `ENGRAM_STARTUP_POLICY`/`ENGRAM_STARTUP_NOTICE` plus a
   deliberate `ENGRAM_URL` and `ENGRAM_BIN`, which the bundled launcher reads
   as an explicit user selection, so it never probes the shared server and
   disables memory with the "could not verify safe server reuse" notice. When
   Shell's own decision variables are present, the launch drops those four
   before anything reads them and the launcher verifies the server itself, as
   on a desktop launch (`main.rs`: `drop_inherited_engram_selection`).
13. **Live reload** (Linux, not in `raw`) — like zterm's window: once a
   second the app checks its own binary; when a build replaces it, it holds
   still for a second and no agent is mid-turn, the app quits (workspaces
   saved) and a detached `sh` reopens the new binary in the same profile, on
   Hyprland in the same workspace (`hyprctl eval hl.exec_cmd`, else plain
   `exec`). Terminals' shells and agents' processes restart; the layout comes
   back. New file `workspace/hot_reload.rs`; hooks: `workspace/mod.rs`
   (module, `watch_own_binary` after `follow_cwd`).
14. **The `claude` profile** — a built-in profile whose agent is
   `gsg-claude-direct` (Claude Code through its bridge) instead of Pi, and
   the `agent_kind` field that says so (`app_profile/mod.rs`: `AgentKind`,
   `CLAUDE`/`CLAUDE_AGENT`, `KIND_ENV` = `GSG_AGENT_KIND`, `pi_agent()`). A
   bare `agent_command` is looked for on the PATH and then beside the app
   binary, so a build's `target/dist` bridge is found. Hooks, each skipped
   only when the profile asks: `pi-rpc/launch.rs` (`pi_agent`, no
   `--append-system-prompt` / `--extension`), `session/lifecycle.rs` (no
   `--session`), `backend/mod.rs` (`shell_version` and
   `installed_shell_version` return `None`), `setup/mod.rs` (no launcher
   probe, no Gentle Shell / setup / provider checks). Test:
   `pi-rpc/tests/claude_direct_launch.rs` drives the real launch with a
   fake bridge.
   Its model picker is the user's own file,
   `~/.config/gentle-shell-gpui/claude-direct-models.toml` (example:
   `zanagsu/claude-direct-models.example.toml`), so the tab offers Claude on
   the subscription and NaN through `nanq` — still plain Claude Code, pointed
   at an Anthropic-compatible `base_url`; adding a model is one entry, no
   rebuild. `crates/claude-direct/README.md` has the shape.

14. **zterm's spaces as the sidebar** — a profile with `zterm_session` (the
   `zanagsu` one defaults to `default`; `raw` has none) shows zterm's own
   spaces in the tab navigator *instead of* the desktop's workspaces, built
   from `zterm ls` (one JSON per pane) and kept live by a `zterm events
   --agents` child (reopened when it ends). One item per space with its number
   and the glyph and colour of its agent's state (the pane no other pane
   opened, heaviest state first — the same pick as zterm's rail): as a tile in
   the folded sidebar and as a space row with a chevron in the expanded one.
   Opening a space shows its tabs (`tab N`, each tab's heaviest pane) and its
   panes, named and with their branch. Choosing a space, a tab or a pane shows
   that pane here through `open_zterm_pane(row)` — the one hook. A pane whose
   agent is claude and whose `zterm ls` line carries a `transcript` (the
   `.jsonl` of its Claude Code session, plus its `session_id`) opens as a
   **native chat**: `features/zterm_chat/mod.rs` reads that file as Claude
   Code writes it and draws it with the desktop chat's pieces — the user's
   bubble (`TextView::markdown` in `ui::prose_style()`), the assistant's
   Markdown, one card per tool (icon, its command or path, input, output),
   and nothing for the kinds of record that are not the conversation. The
   reading is incremental: `gentle_core::claude_transcript::Tailer` keeps a
   byte offset and the half line it could not parse yet, feeds what grew into
   a `gentle_core::transcript::Transcript` (the desktop's own model:
   `type`/`message.content` records become Pi-shaped messages, `tool_result`
   fills its `tool_use`'s card), and never re-reads what it read. The chat's
   header shows the agent, its state (`working`/`ask`/`done`, pushed from the
   link's `zterm events` thread) and a **Terminal** button; the composer sends
   to the pane with `zterm send PANE TEXT --submit` (`--session` when it is
   not `default`), so both sides are the same session. `⌘⇧U` (`ctrl-shift-u`)
   is the way back: it shows the terminal attached to the focused chat pane,
   and from that terminal the chat again. Any other pane, or a claude pane
   whose transcript is not on disk yet, opens the terminal as before
   (`zterm pane-attach PANE`, or the desktop pane already showing it).
   `+` on a space runs `zterm tab new --space N`, the foot's `+` a `zterm space new`,
   and a `×` (on hover in the folded rail) a `zterm close`. While the zterm
   session is there the navigator's search, activity row and new-agent tiles
   make no sense and are left out; without zterm or without the session one
   line says so and nothing else — the workspace search stays for profiles
   without `zterm_session`, which are untouched. New files:
   `features/zterm_link/mod.rs` (the threads, the parsing, the space/tab pick,
   `send_argv`/`send`, headless tests), `features/zterm_chat/mod.rs` (the
   native chat pane and its tail), `core/src/claude_transcript.rs` (the
   `.jsonl` reader and `Tailer`, headless tests),
   `features/workspace/zterm_link.rs` (both navigators, the click, the hook,
   the chat pane, the state push, the actions). Hooks: `features/mod.rs`,
   `workspace/mod.rs` (module, the field, two calls, `ToggleZtermChat`),
   `workspace/panes.rs` (`PaneKind::ZtermChat` is not a folder factory and is
   not restored), `shared/pane.rs` (the kind and its icon),
   `workspace/sidebars/mod.rs` (its label), `workspace/render.rs` (the action
   chain), `app/mod.rs` (the shortcut), `workspace/sidebars/accordion.rs` and
   `workspace/sidebars/compact.rs` (the first line of each navigator),
   `workspace/sidebars/parts.rs` (`sidebar_compact_button`'s visibility),
   `app/integration.rs` (the terminal factory's next program),
   `terminal/mod.rs` (`new_command`, `spawn_pty`'s program),
   `app_profile/mod.rs` (the field).

Upstream's lists get the hooks at their end (the action chain in
`render.rs`, `PaletteAction`'s variants and their arms in `overlays.rs`), so
upstream's own additions rarely touch the same lines. `panes.rs` has three
startup-tab hooks (a split with no focused pane too).

## Pending

- With a profile's own data folder upstream treats the app as an isolated
  copy (`platform/gsd.rs:69`): `gsd` isn't refreshed, so `gsd`,
  `gentle-open` and friends launched outside the app keep pointing at
  upstream's folder.

## Updating

`sh zanagsu/update.sh`: fetches upstream's `main` over https, rebases
`zanagsu` on it and builds `target/dist/gentle-shell-gpui`. On a conflict it
aborts the rebase; on a failed build it puts the branch back; it always returns to the branch it started on and builds with `--locked`; either way the
previous binary stays and `notify-send` says what broke. It never pushes.
When `crates/claude-direct` is in the checkout it builds the `claude`
profile's bridge too and leaves it beside the app binary as
`target/dist/gsg-claude-direct`; a checkout without the crate prints one line
and moves on, and the app build's result doesn't depend on the bridge.

A conflict is almost always one hook line: keep upstream's version, put the
`// zanagsu:` line back where it fits, `git rebase --continue`, then
`cargo clippy --workspace --all-targets --locked -- -D warnings` and
`cargo test --workspace --locked`.
