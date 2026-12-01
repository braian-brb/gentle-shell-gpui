# `gsg-claude-direct`

A bridge that speaks Pi's RPC on stdio and runs Claude Code behind it, so a
`claude` app profile can point `agent_command` here and the tab shows Claude
Code with no UI change.

- `main.rs`: the app's launch arguments (`--mode rpc`, `--version`, folder) and the entry point.
- `bridge.rs`: the RPC loop — commands, responses, events, and the `claude` process lifecycle.
- `map.rs`: Claude Code `stream-json` records turned into Pi events, tested against `fixtures/`.
- `models.rs`: the models and thinking levels reported to the app.
- `desktop.rs`: the `gentle-shell.desktop-rpc/v1` server — subagents and
  background jobs built from Claude Code's own task records.

## What a turn does

`prompt` writes one user message on the `claude` process's stdin
(`-p --input-format stream-json --output-format stream-json --verbose
--include-partial-messages`); the process stays alive between turns. After an
abort or a `set_model`/`set_thinking_level` the process is dropped and the next
turn comes back with `--resume <session id>`, so the conversation survives.

## The desktop channel: subagents and jobs

The app asks a session about its subagents and background jobs with a
`/gentle:desktop <json>` prompt and reads the answer from a `setWidget` request
(widget key `gentle-desktop-rpc`). The bridge answers those prompts itself and
never sends them to Claude Code, so they work while a turn runs.

- **Subagents**: `system`/`task_started` with `task_type: local_agent` opens one
  (id = its `tool_use` id, agent = `subagent_type`); the messages carrying that
  `parent_tool_use_id` (or `agent_id`) are its own thread, never the session's;
  `task_updated`/`task_notification` close it.
- **Jobs**: `task_started` for anything else (`local_bash`) is a background job;
  `task_notification` gives its `output_file`, and `get_job_output` reads that
  file (last 20 lines, control sequences stripped) — Claude Code's own output,
  not a summary.
- `get_commands` lists `gentle:desktop`, which is the gate the app reads before
  it opens the channel at all.
- Advertised methods: `capabilities`, `get_snapshot`, `list_subagents`,
  `get_subagent_thread`, `list_jobs`, `get_job_output`; events `agents_update`
  and `jobs_update`. There is no per-subagent or per-job cancel: Claude Code has
  none this bridge can reach, so `cancel_job`/`cancel_subagent` are not
  advertised and answer `unsupported_method` if asked anyway.
- A screenshot in a tool result (`mcp__playwright__*`, `mcp__claude-in-chrome__*`
  or any `image` block) keeps its image block, so the app draws it in the chat
  the same way it draws a Pi tool result's screenshot.

## Environment

| Variable | Meaning |
| --- | --- |
| `GSG_CLAUDE_BIN` | The `claude` program (default `claude`). |
| `GSG_CLAUDE_PERMISSION_MODE` | `--permission-mode` for every launch (default `bypassPermissions`). |
| `GSG_CLAUDE_ARGS` | Extra arguments, split on whitespace (e.g. `--model claude-haiku-5-5`); its `--model` is the one reported to the app. |
| `GSG_CLAUDE_MODEL` | Model when no `--model` was given. |

## Permissions: a tool that needs a yes

With any mode but `bypassPermissions` (and `plan`), the launch adds
`--permission-prompt-tool stdio`, so Claude Code stops before a tool it may not
run and asks over the control protocol (`control_request` with
`subtype: can_use_tool`, the same ask the Claude Agent SDK turns into its
`canUseTool` callback). `permissions.rs` turns it into a `select` dialog the app
draws — *Allow once* / *Always allow in this session* / *Deny* — and the app's
`extension_ui_response` back into the `control_response` Claude Code waits for.
An allow echoes the tool input back; *always* also keeps the rules Claude Code
itself suggested (`permission_suggestions`). A dismissed dialog denies.

## Reopening a conversation

The app filters `--session` out for a `claude` profile (it is Pi's own flag), so
the bridge keeps the conversation itself: `resume.rs` writes the session id
Claude Code gave each folder to `<data dir>/claude-direct/sessions.json`
(`GENTLE_SHELL_GPUI_DATA_DIR`, else `~/.local/share/gentle-shell-gpui`), and the
next launch resumes it with `--resume <id>`. `get_messages` reads that session's
transcript (`~/.claude/projects/<cwd with dashes>/<id>.jsonl`) so the tab draws
the history it had; a subagent sidechain stays out. `new_session` starts fresh
and forgets the folder's id.

## Not done yet

- **Interactive permissions**: Claude Code runs in one fixed permission mode;
  a tool asking for permission is not forwarded to the app as an
  `extension_ui_request`. The bridge has no permission dialog: that is the next
  phase, and it is why `GSG_CLAUDE_PERMISSION_MODE` defaults to
  `bypassPermissions`.
- **Permission mode from the app**: the desktop channel does not advertise
  `get_permission_mode`/`set_permission_mode`, so the app's picker uses its
  legacy path; the mode still comes from `GSG_CLAUDE_PERMISSION_MODE`.
- `get_commands` answers only `gentle:desktop` (Claude Code's slash commands are
  not listed), and `compact`, `export_html`, `switch_session` and `abort_bash`
  answer `success:false`.
- Per-message cost is reported as zero; the run's cost arrives in `agent_end`
  and `get_session_stats`.
- `abort` asks Claude Code to interrupt and drops the process if the turn does
  not close within 4 s.
