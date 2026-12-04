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
(`terminal` | `agent` | `claude`), `frame` (`flat` | `cards`), `env`, and
what a new agent opened with Alt+A runs: `alt_a_agent` (`claude` = Claude Code
through `gsg-claude-direct` for that pane, whatever the profile's agent; `pi` =
the profile's agent), `alt_a_model` and `alt_a_effort` (a thinking level; an
empty value leaves it to the bridge: the `default` of
`claude-direct-models.toml`, effort `off`). Built-in: `zanagsu` opens
`claude`, `claude-opus-5-5`, `medium`; the others their own agent. A profile named like a built-in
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
   it back the same way; only this workspace's panes count, this tab first:
   from a terminal, an agent in the folder its shell is in *now* (`/proc`,
   so after a `cd` or `z`), else a split with a new agent there running the
   profile's `alt_a_agent` — in zanagsu Claude Code on `claude-opus-5-5` at
   `medium` effort, through `gsg-claude-direct` for that pane only
   (`SessionView::set_claude_direct`, `app_profile::direct_launch`; the
   bridge reads `--thinking`); from an agent, a terminal in its folder, else
   any terminal of the workspace, else a split; a filled pane of another
   workspace is never the one in front), Alt+1..9 tab N, Alt+F / Alt+S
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
9. **zterm's rail** — with the flat frame and the tabs on top, a 48 px
   column at the left: one 28 px chip per workspace (a click goes there, like
   Alt+U I O …), nothing else: its orchestrator (the first agent in tab
   order, else its shell) as a big icon in the middle and its number small in
   the top left corner, or just the number when it has no panes; the shown one's tabs are the
   strip on top. The chip's border is its panes' heaviest state (ask > error
   > working > done > idle: amber, red, the native running line, faint green,
   none); one that asks hangs as a bubble on its top right corner (its kind
   icon and `?`), the others as 11 px avatars on its bottom edge (Claude's
   asterisk, Pi's π, a shell's `>_`, ringed in their state's colour), three
   and a `+N`. The shown workspace stands out: a 3 px accent bar on the
   rail's edge, the chip tinted with the accent, its number bold and bright
   (the others dim), and an accent border when no state draws one. A
   desktop agent is Claude when it runs Claude direct or follows a zterm pane (`Pane.direct`, cached in `sync_chrome`), else Pi.
   New file `workspace/sidebars/zterm_rail.rs`. Hooks: `sidebars/mod.rs`
   (module), `workspace/render.rs` (after the flat frame's hook),
   `workspace/mod.rs` (`Pane.direct`), `workspace/panes.rs` and
   `workspace/tab_panel.rs` (its default).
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
   still for a second and no agent of this process is mid-turn (tabs that
   follow a zterm pane don't count: their agent survives in zterm), or 10 min
   passed anyway (`GS_RELOAD_CAP_SECS`), the app quits (workspaces
   saved) and a detached `sh` reopens the new binary in the same profile, on
   Hyprland where this window was (`hyprctl eval hl.exec_cmd` with zterm's
   rules: workspace, floating size and place, fullscreen, focus only if it
   had it; else plain `exec`). Terminals' shells and agents' processes restart; the layout comes
   back. While it waits a title bar pill says so ("Reload pending · N
   working · Xm", click = now); every step goes to
   `$XDG_RUNTIME_DIR/gentle-shell-gpui-reload.log`. The relaunch passes the
   user's `XDG_*_HOME` and data dir (`app_profile::user_var`). New file
   `workspace/hot_reload.rs`; hooks: `workspace/mod.rs` (module,
   `watch_own_binary` after `follow_cwd`), `workspace/render.rs` (the pill,
   before the update pill).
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

14. **The pane host's spaces as the sidebar** — a profile names a pane host
   (`pane_host: { kind: "zterm", session: "default" }`; the `zanagsu` and
   `claude` profiles default to zterm's `default` session, `raw` has none, and
   the old `zterm_session: "default"` string is still read) and the tab
   navigator shows that host's own spaces *instead of* the desktop's
   workspaces. Neither the sidebar nor the Claude bridge calls a terminal's
   command line: both speak `pane_host::PaneHost` (`crates/pane-host`), whose
   one implementation today is zterm (`pane_host::zterm`). The link reads the
   panes with `host.list()` and keeps them live with `host.events(&[])` (a
   child, one JSON per line, reopened when it ends). One item per space with
   its number and the glyph and colour of its agent's state (the pane no other
   pane opened, heaviest state first — the same pick as zterm's rail): as a
   tile in the folded sidebar and as a space row with a chevron in the
   expanded one. Opening a space shows its tabs (`tab N`, each tab's heaviest
   pane) and its panes, named and with their branch. Choosing a space, a tab or
   a pane shows that pane here through `open_zterm_pane(row)` — the one hook.
   A pane whose agent is claude and whose listed line carries a `transcript`
   (the `.jsonl` of its Claude Code session, plus its `session_id`) opens as a
   **normal agent tab** whose agent command is the Claude bridge in follow
   mode: `SessionView::set_zterm_follow` (called before the backend starts)
   makes `session/lifecycle.rs` launch `gsg-claude-direct --mode rpc --host
   zterm --host-session <S> --follow-pane <N>`, for that tab only — the app's
   profile stays the one it was, and the tab gets no `--session` of its own.
   The bridge takes the history from the pane's transcript and streams the
   live turn as Pi RPC events, so the desktop draws it with its own chat:
   bubbles, Thought, tool cards and dialogs, nothing hand-drawn. Two record
   kinds of that transcript are not the conversation: a `user` record another
   part of Claude Code wrote (`origin.kind` other than `human` — a
   `task-notification`, a peer) is never a bubble, it goes out as a message
   with `role: "notice"` and the app draws it as the small system row every
   other status line uses (`<summary>` only, in `crates/core/src/transcript.rs`);
   a `queue-operation` (`enqueue`/`remove`/`dequeue`) is a prompt waiting
   behind the turn, published as Pi's `queue_update` so the session's activity
   line says `N queued` — the prompt's own `user` record arrives when Claude
   Code really sends it, and nothing is drawn twice. Claude Code writes a
   block to its transcript only once the block is whole (a long answer lands
   10 s or more after the pane drew it), so while the pane works the bridge
   reads the pane's screen each tick (`PaneHost::screen`, `zterm read
   --visible`, ~1 ms) and the last item above the spinner — an answer `● …`
   or a tool line `▎ …` — goes out as a live text block (`live_item`,
   `Stream::live`); its record takes that block's place in the same message,
   and an item the transcript already holds (`settled_head`, the screen's
   last item when the transcript last grew) is never shown live. A prompt the desktop
   sends while the pane works is typed anyway (Claude Code queues typed input)
   and answered `queued`, never refused.

   A **Pi (gs) pane** follows the same way (`zterm_link::runs_pi`: agent
   `pi`/`gs`): zanagsu.dots `extensions/zterm-status.ts` writes `sid:<id>
   tp:<session file>` into its zterm state file, so `zterm ls` lists Pi's
   session `.jsonl` as the pane's `transcript`, and the tab's bridge gets
   `--follow-format pi` (`ZtermFollow.pi`). `crates/claude-direct/src/follow_pi.rs`
   reuses follow mode's readers and `Tail` but translates nothing: Pi's
   session file already holds Pi's messages, so `get_messages` is the branch
   the file ends on (`parentId` chain from the last entry; gs's `system`
   message left out) and each `message` entry appended later goes out as Pi's
   own events (an assistant message streamed block by block, its tool calls
   started, a `toolResult` ending its call). The file is only read — no second
   Pi opens it. Prompt → `send --submit`, abort → Esc, the turn opens on a user
   message or `working` and closes on `done`/`idle`, and a Pi dialog
   (`select`/`confirm`/`input` in the ask) is answered by option number or
   text. The draft is not shared with a Pi pane (its box is not Claude Code's
   `›` line), and the Desktop channel is Claude-only. A Pi pane that names no
   transcript (an older zterm-status) opens the terminal as before; one that
   names a file not written yet (a `gs` just started) is a chat already, with
   the model of its `--model`, else Pi's default (`settings.json`).

   The model chip is the pane's: follow mode reads it from the transcript
   (Claude Code: the last reply's `message.model`, matched to the catalog id
   — a reply never says `[1m]`, so the same base model keeps it — or
   `/model`'s own `Set model to \`Opus 5.5\`` answer, matched by name; until
   then Claude Code's `settings.json` `model`, aliases like `opus` included.
   Pi: the last `model_change` or assistant reply's provider/model) and says
   a change with a `model_changed` event, which the app's `events.rs` applies
   to `models.current`. Picking a model types `/model <id>` (Pi: `/model
   provider/id`) into the pane; `set_model` answers with the model the pane
   still runs and the app takes the answer (`rpc.rs::set_model`), so the chip
   moves only once the transcript confirms it. A model behind another
   endpoint (`base_url`) is refused: a running Claude Code cannot switch
   backend. Claude Code's effort is not in its transcript, so a Claude follow
   tab reports `reasoning: false` (no thinking chip) and refuses
   `set_thinking_level`; Pi reports its `thinking_level_change` level
   (`thinking_level_changed` on a change) and `set_thinking_level` types
   `/thinking <level>`.

   The same follow tab serves `gentle-shell.desktop-rpc/v1` from those
   transcripts, so the agents dock, the jobs chip and the counters follow the
   pane as they follow a tab of their own: `get_commands` lists
   `gentle:desktop`, a `/gentle:desktop <json>` prompt is answered locally
   (never typed into the pane) with a `setWidget` on `gentle-desktop-rpc`, a
   subagent is the `Agent`/`Task` tool call plus its own file
   (`<session>/subagents/agent-<id>.jsonl` with its `.meta.json`, tailed like
   the session's, for the thread), and a command sent to the background
   (`Bash` with `run_in_background`) plus its `task-notification` is a job with
   its status, exit code and output. `cancel_subagent`/`cancel_job` stay
   unadvertised: Claude Code has none this bridge can reach, and
   `get/set_permission_mode` are the pane's own, so a follow tab answers
   `capabilities` without them (`desktop::follow_capabilities`). The tab opens
   working when zterm lists the pane as `working`/`ask` (`agent_start` from
   `seed_from_list`), the history it opens on is read into those lists once
   (jobs and subagents started before the tab, with their status), and a
   notification Claude Code absorbs mid-turn — a `queued_command` attachment
   with `commandMode: task-notification`, plus its `queue-operation` pair —
   closes its job or subagent and never counts as queued. In mirror mode
   zterm's top strip shows the same spinner (amber dot on `ask`) after a tab
   working, and a compact pane tile shows it in place of the agent glyph
   (`workspace/zterm_link.rs`, `state_slot`). The folded rail draws each space as zterm's rail
   chip (patch 9's `rail_chip`: its orchestrator, its number, state border,
   ask bubble, the other panes hanging below, the shown space marked), with no
   pane rows, `+` or `×`: a click shows the space.

   `⌘⇧U`
   (`ctrl-shift-u`) toggles between that tab and the terminal attached to the
   pane (`zterm pane-attach PANE`, through the host's `attach_command`). A claude pane with no transcript yet (a `claude` just started, no prompt sent)
   is a chat from its first frame too — typing `claude` or `gs` in a shell pane
   turns its terminal into the chat (`zterm_promote`) — with the model of its
   `--model` (`PaneHost::launch_model`, read from `/proc`), else the settings'
   one; the bridge follows the file once it is named or written. Any other
   pane opens the terminal as before. A follow tab is not restored on restart: `Pane.follow`
   makes `saved_pane` skip it, and the sidebar opens it again. `+` on a space
   runs the host's `create_tab(Some(N))`, the foot's `+` its `create_space`, and
   a `×` (on hover in the folded rail) its `close(pane)`. The horizontal tab
   strip on top is zterm's own too: one tab per tab of the space the rail
   chose, with its agent's glyph in its state's colour and its name (the
   label, else the pane's title, else the space), and the one on screen
   marked — the tab whose pane the desktop is showing. A click is
   `open_zterm_pane` of that tab, so the desktop tab already following it
   comes back instead of a second one; its `+` the host's
   `create_tab(Some(N))` there, and a `×` on hover closes the tab with the
   host's `close` on each of its panes. Choosing another space in the rail
   changes the strip, and the same `list` and `events` keep both sides the
   same (a rename in zterm, `ev rename`, is re-read like any change). A
   rename here goes to the host: Alt+Shift+N (the space the rail shows) and
   Alt+Shift+R or a right click on a strip tab (that tab) open the workspace
   rename field in the strip with the current name (`ZtermRename`,
   `start_zterm_rename`); Enter sends it through one worker that keeps the
   host's requests in order (`Op`, the latest focus of a burst wins), the
   name trimmed and after `--`. A desktop workspace rename stays the
   desktop's. e2e-sync.sh also drives renames through `GSG_LINK_CMD=<file>`
   (`rename-space NAME` / `rename-tab NAME` lines, a test hook). Focus goes
   both ways: a pane the person chose here (a key, a click on the rail or the
   strip: `user_nav`) is sent to the host with `focus` once on screen (zterm
   moves its window's view, never the keyboard); nothing that changes by
   itself (startup, a pane zterm closed, a followed focus) is sent. A host
   `ev focus` (zterm's own window, `zterm focus`, `tab new --focus`) shows that
   pane here (`zterm_host_focus`), waiting up to 3 s for its row (dropped as
   soon as the person moves; Alt+A / Alt+C picks count as theirs); a pane with
   no chat and no tab here only marks its space (no pile of attached
   terminals). The echo of our own request clears it and is not followed, so
   nothing bounces; `Link::space_tabs` is the pick, with `selected`/`current_space`
   saying whose tabs they are. While the host's
   session is there the navigator's search, activity row and new-agent tiles
   make no sense and are left out; without the host or without the session one
   line says so and nothing else — the workspace search stays for profiles
   without a `pane_host`, which are untouched. `features/zterm_chat/mod.rs` and
   `core/src/claude_transcript.rs` (the hand-drawn chat and its tail) are gone.
   New files: `crates/pane-host/src/lib.rs` (the interface: `PaneHost`,
   `PaneInfo`, `PaneEvent`, `Ask`, `EventStream`, the parsing, headless tests),
   `crates/pane-host/src/zterm.rs` (zterm's one implementation, headless
   tests), `features/zterm_link/mod.rs` (the host, the two threads, the
   space/tab pick), `features/workspace/zterm_link.rs` (both navigators, the
   click, the hook, the follow tab, the actions). Hooks: `features/mod.rs`,
   `Cargo.toml` (the crate), `workspace/mod.rs` (module, the field, two calls,
   `ToggleZtermChat`, `Pane.follow`), `workspace/panes.rs` (the follow flag's
   default), `workspace/persistence.rs` (`saved_pane`), `session/mod.rs`
   (`ZtermFollow`, `set_zterm_follow`) and `session/lifecycle.rs` (the launch),
   `shared/pane.rs` (the kinds), `workspace/sidebars/mod.rs` (the labels),
   `workspace/render.rs` (the action chain), `workspace/view.rs`
   (`render_tabs` hands the strip to the link in mirror mode), `app/mod.rs`
   (the shortcut),
   `workspace/sidebars/accordion.rs` and `workspace/sidebars/compact.rs` (the
   first line of each navigator), `workspace/sidebars/parts.rs`
   (`sidebar_compact_button`'s visibility), `app/integration.rs` (the terminal
   factory's next program), `terminal/mod.rs` (`new_command`, `spawn_pty`'s
   program), `app_profile/mod.rs` (`pane_host`, `follow_bridge_bin`).

The pane-host contract: adding tmux or wezterm is one implementation of
`PaneHost` (`crates/pane-host`), named in the profile as `pane_host.kind`, and
nothing else. A host implements `kind`, `session`, `list` (its `PaneInfo`s: id,
space, tab, title, cwd, agent, state, the Claude `transcript` and `session_id`,
space name, label, branch, parent), `events(&[u64])` (a stream of `PaneEvent`s:
`open`/`close`/`state`/`cwd`/`ready`, with the pane's info and, for an ask, its
`Ask`; it ends when the host does and the caller opens another),
`send(pane, text, submit)`, `keys(pane, keys)`, `answer(pane, choice, text)`,
`draft(pane)` (the text of the pane agent's own input box, `None` when the host
cannot read it) and `set_draft(pane, text)` (put it there, never submit)
(optionally `attach_command`; optionally `create_tab`, `create_space` and
`close`, whose defaults are the `pane_host::unsupported` error). A host's
events must carry the pane's Claude transcript path and session id: that is what
the follow tab reads. A host without `answer` returns the unsupported error and
the app shows the terminal instead of a dialog — never a dead dialog. The
bridge for a follow tab is launched as `gsg-claude-direct --mode rpc --host
zterm --host-session <S> --follow-pane <N>`, so it speaks the same interface
and knows nothing of zterm's CLI.

The shared draft has the pane's box as its only source of truth:
`draft(pane)` reads the screen (`zterm read PANE --visible`) and keeps the
`›`/`> ` line(s) between the box's rules, and `set_draft` clears the box the
way Claude Code does and types without Enter; a screen it cannot recognize is
`None`, never a guess. The desktop's half
(`features/session/view/draft.rs`) reads every 500 ms while the tab is the one
on screen and types what the person wrote in its composer after a 400 ms
pause, the person's keystrokes always winning over a read. It is off unless
the profile asks for it (`share_draft: true`): it types into a pane the person
may be using.

15. **A helper's thread as a chat** — the Agents window gets a **Chat** tab
   (Agents · Chat · Activity · Jobs) that draws the selected helper's thread
   as a read-only session chat, through the transcript's own row code: the
   prompt it got as your bubble (the widget's `prompt`, else the args of the
   transcript tool call whose id is the helper's), then the thread mapped to
   transcript items (`activity::transcript_item`; `tool_item` maps Claude
   Code's `Bash`/`Read`/`file_path`/`WebFetch` to pi's names and closes cut
   JSON args) and drawn by `render_chat_rows`: answers as Markdown, empty
   thoughts hidden, runs of finished steps folded to the same summary line
   ("Read 3 files · Ran 2 commands", `run_line` takes the items and their
   base index) and the same centred column (`row_frame`, `card_gap`, shared
   with `render_row`). `tools::summarize` falls back to a call's
   `description` or first text argument when it has no known subject. Clicking a helper (a row of the list, the docked panel,
   the right sidebar's counter, a `subagent_run` line) opens it on Chat
   scrolled to its last message, and it stays at the end as the thread grows
   unless you scrolled up; the docked panel's thread is a chat too. Activity
   and Jobs are unchanged. Files: `core/src/activity.rs` (`tool_item`),
   `tools.rs`, `session/view.rs` (`CHAT_BASE`, `render_chat_rows`,
   `run_line`, `row_frame`, the `subagent_run` click), `session/agents.rs` (the tab, `follow_chat`,
   `stick_chat`, `helper_prompt`, `render_thread_chat`, `thread_text`),
   `session/agents_dock.rs`.

   **Agents strip over the composer** (`session/view/agents_strip.rs`): while a
   helper or a background job runs (or ended under 5 s ago), Claude Code's list
   above its prompt: `main` (the turn's clock) then one row per helper (state
   dot, agent name, one line of what it does now: the bridge's `now`, the last
   tool call's `description` or its last text, `Agent::now` in
   `claude-direct/src/desktop.rs`) and per job (`bash`, its label), with its
   time and `↓ N tokens` of output on the right, ticking every second. It sits
   over the activity line; the Helpers chip stays as the full list (finished
   ones too) and the transcript's `Working…` line as the session's spinner. With the composer empty, ↓ walks into it
   (`strip_key`, ahead of prompt history in the tab's keystroke
   interceptor), Enter or a click opens that helper on Chat (a job on Jobs),
   Esc or ↑ from the top goes back to typing.
16. **Hot mode: the app reloads in its own window** — also the daily
   launch (below). `sh zanagsu/hot-app.sh` builds into `target/hot`
   (`-C prefer-dynamic`): the base `hot-app-base`, `libhot_deps.so` (the
   stable part: GPUI, the Kit, `gentle-keep`, `pi-rpc`) and the app as
   `libgentle_shell_gpui.so` (`crates/app` is a lib plus a 3-line `main.rs`;
   feature `hot`). `GENTLE_SHELL_GPUI_DATA_DIR=<own folder> sh
   zanagsu/hot-app.sh run` opens it (the base refuses without its own data
   folder: the hot mount skips the instance claim); `sh zanagsu/hot-app.sh
   app` in another shell rebuilds the app and the running base swaps it in
   the same window and pid: the old build saves its layout
   (`gentle_hot_unmount`), its root goes with `gentle_keep::set_reloading`
   on, so terminals (`TerminalView::kept`, key in `SavedPane.keep`) and
   agents (`agent:<file>`) park instead of ending, the new build restores the
   layout and takes them back (the base waits one placeholder frame first:
   the last frame holds the shown views). What a tab not built yet will take
   stays parked; each parked thing carries its own shutdown and ends only
   when no pane of the layout names it (`gentle_keep::retain`, at the mount
   and on every save: a closed tab ends its own). A change to the
   stable part (`crates/hot-deps`, `crates/keep`, the base, `Cargo.lock`,
   the compiler or flags) changes `HOT_BASE_ID`: the base sees another
   `HOT_UI_BASE_ID` (or a failing dlopen) and, once `sh zanagsu/hot-app.sh`
   rebuilt it, `exec`s the new base (whole relaunch). Protocol and limits:
   `crates/hot/README.md`; test: `sh zanagsu/e2e-hot-app.sh`.
   `HOT_METADATA=const` (incremental, about 6-8 s per reload instead of
   20 s) builds against the patched gpui (`zanagsu/hot-gpui.patch`) through
   `--config` and its own lock in `target/hot`, so the root `Cargo.lock` never
   changes; the base then runs the generation protocol (`gpui::hot`, reset
   after the old views park, the Kit re-initialised in stable mode). Measured
   with `HOT_PROFILE=hot HOT_LINKER=lld`: dylib 7.5-7.8 s, cdylib 6.0-6.5 s;
   it stays opt-in (default `new`) until the reviewer's open points in
   `crates/hot/README.md` are covered.

   **Daily launch.** `zanagsu/update.sh` builds the hot mode in its own
   target dir (`HOT_DAILY=1 sh zanagsu/hot-app.sh`: `target/hot-daily`,
   profile `hot`, cdylib, lld), then `target/dist`; only when both built it
   installs base, `libhot_deps.so` and app into `target/hot-daily/live`
   (`hot-app.sh install`: a copy beside it, swapped in with one
   `mv --exchange`, so a failed install never leaves a mix), the only dir
   the daily desktop runs from and watches. Dev builds and the e2e use
   `target/hot` and never write it. `target/dist/gentle-shell-gpui` in
   profile zanagsu (the launcher in `~/.local/bin`, and the close/open
   relaunch of an older desktop) first forwards to a running app, then execs
   `HOT_DAILY=1 zanagsu/hot-app.sh run` with `GSG_HOT_DIST` = itself when
   the install is there; `--device`, `--browser`, `--screen`, `workspace` and
   a forwarded `--open-url` never exec the base. The base keeps
   `GSG_HOT_DIST` and `LD_LIBRARY_PATH` in gentle-keep's process store and
   takes them (and `HOT_PROFILE`, `HOT_DAILY`) out of the environment the
   app's terminals and agents inherit; a daily base outside
   `target/hot-daily/live` (the old `target/hot/hot` layout) goes back
   through `target/dist`. The first mount claims the instance with
   `instance::claim_raw` (its listener thread hands raw connections to a
   channel in the process store) and opens the launch's folder, `--prompt`
   and `--open-url`; every mount decodes and acts on the requests with its
   own types (the unmount drops its task; the channel keeps what arrives in
   between). Each mount only adopts the profile the process applied
   (`app_profile::adopt`, no environment writes), writes shims and
   extensions naming `target/dist`, and sets the window's should-close and
   Ctrl+Q; the base quits when the last window closes and starts GPUI with
   the normal app's windowing (`gentle_hot_windowing`). A base that can't
   start, or an app that doesn't load at start, execs `target/dist` back
   with `GSG_HOT=0` (normal mode: close/open reload of `hot_reload.rs`;
   `main` drops the variable). Tests: `zanagsu/e2e-hot-app.sh` (reloads,
   focus with a second window) and `zanagsu/e2e-hot-daily.sh` (the daily
   chain on a copy of the layout: requests before and after reloads, shims,
   a terminal's environment, `--profile X workspace …`, a relaunch for a
   new base, closing the window).
   Launch details: `main` skips `--profile X` / `--profile=X` before the
   command (`workspace`, `--device`, …). Two launches at once: forward or
   listen happens under `instance.lock` in the data dir (`main` around
   `claim`; the daily base takes it before loading the app and the first
   mount releases it after `claim_raw`), so the second forwards. A relaunch
   for a new base execs with the same args plus `GSG_HOT_RELAUNCH=1`: the
   first mount restores the last workspace and does not repeat the folder,
   `--prompt` or `--open-url`; if that exec fails the same build mounts
   again (as a reload) and keeps taking requests. In the daily desktop
   `adopt` rebuilds the user's environment from `GSG_PROFILE_SET` (those
   keys as unset), so switching profile works, and the profile switch and
   palette's Install `gsd` run `target/dist` (`crate::app_exe`), never the
   base. A dev base refuses a `GENTLE_SHELL_GPUI_DATA_DIR` that
   `GSG_PROFILE_SET` lists (inherited from a daily terminal).
   Accepted: a browser request waiting for a page while a reload swaps the
   build gets "closed"; connections queued while the base relaunches (exec)
   are cut and their command fails.

Upstream's lists get the hooks at their end (the action chain in
`render.rs`, `PaletteAction`'s variants and their arms in `overlays.rs`), so
upstream's own additions rarely touch the same lines. `panes.rs` has three
startup-tab hooks (a split with no focused pane too).

## Worktrees

New worktree: `sh zanagsu/wt.sh NAME [BRANCH]` (outside the sandbox) puts it in `~/Dev/gentle-shell-gpui-wt/NAME` with `target/debug` and `target/dist` reflinked from the main checkout (or, if it is building or has another `Cargo.lock`, the worktree that built last), and source mtimes aligned, so its first build takes under a second instead of ~4 min (~620 crates from zero), and a background build warms the incremental cache (~30 s, nice 10) so the first edit takes ~5 s; `sh zanagsu/wt.sh seed [DIR]` seeds one made with `git worktree add`.

## Landing branches in zanagsu

Nobody merges a branch into `zanagsu` by hand or runs the gate for that: with
the branch committed, hand it to the queue,
`sh ~/Dev/zanagsu.dots/claude/integra/cola.sh pedir gentle-shell-gpui <branch> [lanes]`
(without lanes they are inferred from the files touched). The queue merges
over the live branch, runs the gate on those lanes and, when it is green,
advances it and installs the new live desktop (never a git push). If a pedido bounces (conflict or
red gate), fix the branch and ask again. A reference-transaction hook refuses
to move `zanagsu` outside the queue (`INTEGRA_SUBIR=1` does it by hand).

A fix for a bug the user saw adds its case to the e2e of that area
(`zanagsu/e2e-*.sh`), so the gate keeps it fixed from then on. The gate itself
runs in its own fixed checkout (`~/Dev/gentle-shell-gpui-gate`, fast
incremental `release` build, e2e in parallel lanes; `GATE_HERE=1` builds and
runs in the calling tree, `GATE_JOBS=1` in series; logs in
`$TMPDIR/gate-last/`, times in `~/.local/state/zanagsu-gate/times.tsv`).

## Pending

- A follow tab reads a subagent through `<session>/subagents/agent-<id>.jsonl`
  plus its `.meta.json` (the 2.1.333 layout): a subagent without that meta is
  not listed, and one that never says `finished` keeps its `running` status
  unless a `task-notification` arrives. An `AskUserQuestion` with several
  questions still shows only the first one.
- Only zterm is a pane host. The interface is ready (`crates/pane-host`);
  tmux and wezterm have no implementation yet.
- With a profile's own data folder upstream treats the app as an isolated
  copy (`platform/gsd.rs:69`): `gsd` isn't refreshed, so `gsd`,
  `gentle-open` and friends launched outside the app keep pointing at
  upstream's folder.

## Updating

`sh zanagsu/update.sh` (outside the sandbox): fetches upstream's `main` over
https and, when `zanagsu` doesn't have it yet, tags `zanagsu` as
`pre-update-main-<sha>`, merges `origin/main` into its own branch
`zanagsu-upstream-<sha>` in its own worktree (`zanagsu/wt.sh`), checks that it
builds and hands it to the queue with every gate lane (`cola.sh pedir
gentle-shell-gpui <branch> todas`). The queue gates it and installs the new
live desktop like any other branch; it never pushes. It merges instead of
rebasing: `zanagsu` is a history of queue merges, and the hook refuses to
move it outside the queue.

On a conflict the worktree is left mid-merge and `notify-send` says so:
resolve there, commit, and run `update.sh` again, which picks the branch up.
`rerere` is on, so a resolution recorded once is replayed the next time. The
rule: upstream's structure (now i18n: `language::text(cx, "key")`) and our
patch on top; when upstream does the same thing better, take upstream and
drop ours. After the merge commit, `cargo check --workspace --all-targets
--locked` usually still has semantic breaks (a struct literal in upstream's
new tests missing our fields, a signature that now takes `cx`), and
`node scripts/check-locales.mjs` must pass: our UI text goes through
`language::text` with keys in every `crates/core/locales/*.json`, or, for
now, in `known_untranslated` of `scripts/locale-literals.allow.json`.

Before a big update, a backup outside the repo: a bundle of every branch,
the layer as one diff (`git diff <merge-base> zanagsu`), the live binaries
and the profiles' data folders (the 2026-12-04 one, with `VOLVER-ATRAS.md`
and `CATALOGO.md`, which patches upstream replaced and which clash, is in
`~/backups/gentle-shell-gpui-zanagsu-20261204/`).
