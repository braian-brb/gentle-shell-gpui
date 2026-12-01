# `gsg-claude-direct`

A bridge that speaks Pi's RPC on stdio and runs Claude Code behind it, so a
`claude` app profile can point `agent_command` here and the tab shows Claude
Code with no UI change.

- `main.rs`: the app's launch arguments (`--mode rpc`, `--version`, folder) and the entry point.
- `bridge.rs`: the RPC loop — commands, responses, events, and the `claude` process lifecycle.
- `map.rs`: Claude Code `stream-json` records turned into Pi events, tested against `fixtures/`.
- `catalog.rs`: the models the picker offers and the backend each one rides on, read from the user's file or the built-in list.
- `models.rs`: what the app asks around them (the thinking levels and `--effort`).
- `desktop.rs`: the `gentle-shell.desktop-rpc/v1` server — subagents and
  background jobs built from Claude Code's own task records.

## What a turn does

`prompt` writes one user message on the `claude` process's stdin
(`-p --input-format stream-json --output-format stream-json --verbose
--include-partial-messages`); the process stays alive between turns. After an
abort or a `set_model`/`set_thinking_level` the process is dropped and the next
turn comes back with `--resume <session id>`, so the conversation survives.

## Models: one file, any Anthropic-compatible backend

`get_available_models` reports whatever
`~/.config/gentle-shell-gpui/claude-direct-models.toml` (or `GSG_CLAUDE_MODELS`)
lists, grouped by the `provider` of each model, which is the header the picker
draws: `Anthropic` and `NaN` by default. `zanagsu/claude-direct-models.example.toml`
in this repo is the file to copy. Adding a model is one `[[provider.model]]`
entry — no rebuild — and without the file the built-in list runs: Claude on the
user's subscription (Opus 5.5, Fable 5.2, Sonnet 5.5, Haiku 5.5, and the `[1m]`
1M-context variant of each) plus NaN's models.

```toml
[[provider]]
id = "nan"
name = "NaN"
base_url = "http://127.0.0.1:7471"   # `${ANTHROPIC_BASE_URL}`
api_key = "nanq"                     # or api_key_env / api_key_file
subagent_model = "deepseek-v4-flash" # CLAUDE_CODE_SUBAGENT_MODEL

[[provider.model]]
id = "deepseek-v4-flash"
name = "DeepSeek V4 Flash"
context = 1000000
reasoning = true
```

A provider with a `base_url` is still plain Claude Code: the launch adds
`ANTHROPIC_BASE_URL`, the token (`ANTHROPIC_AUTH_TOKEN`, with `ANTHROPIC_API_KEY`
blanked so the subscription login does not win), and
`ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU,FABLE}_MODEL` plus
`CLAUDE_CODE_SUBAGENT_MODEL` so subagents and background tasks use the same
backend. Tools, hooks, prompt and `CLAUDE.md` stay Claude Code's; nothing of Pi
is involved. Without a `base_url` no environment is set and `claude`'s own login
is the auth.

NaN has no Anthropic endpoint (its `/v1/messages` is 404), so `base_url` there
points at `nanq`, the local queue, which translates Messages ⇄ OpenAI
`chat/completions` and applies NaN's rpm and per-model limits.

`set_model` keeps the conversation: the process is dropped and the next turn
resumes the same Claude Code session (`--resume <id>`) against the new backend.
Switching back and forth between Anthropic and NaN works because no thinking
block is ever recorded for a non-Anthropic backend — `nanq` drops the upstream
reasoning instead of translating it, since its signature only means something to
Anthropic.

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
| `GSG_CLAUDE_PERMISSION_MODE` | `--permission-mode` for every launch (default: the mode the app kept, else `bypassPermissions`). |
| `GSG_CLAUDE_ARGS` | Extra arguments, split on whitespace (e.g. `--model claude-haiku-5-5`); its `--model` is the one reported to the app. |
| `GSG_CLAUDE_MODEL` | Model when no `--model` was given. |
| `GSG_CLAUDE_MODELS` | The models file (default `~/.config/gentle-shell-gpui/claude-direct-models.toml`). |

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

The app's mode picker works too: the Desktop channel advertises
`get_permission_mode` / `set_permission_mode`, mapped onto Claude Code's own
vocabulary (`normal`→`default`, `auto`→`acceptEdits`,
`yolo`/`super-yolo`→`bypassPermissions`). A pick drops the process so the next
turn starts in the new mode (at the end of the turn when one is running), and
`persist: true` keeps it in `<data dir>/claude-direct/permission-mode.json` as
the mode new sessions start in.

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

- `get_commands` answers only `gentle:desktop` (Claude Code's slash commands are
  not listed), and `compact`, `export_html`, `switch_session` and `abort_bash`
  answer `success:false`.
- Per-message cost is reported as zero; the run's cost arrives in `agent_end`
  and `get_session_stats`.
- `abort` asks Claude Code to interrupt and drops the process if the turn does
  not close within 4 s.

## Following a pane (`--follow-pane`)

`gsg-claude-direct --mode rpc --host zterm --host-session default
--follow-pane 7` is the agent command of a tab that shows a zterm pane already
running Claude Code: nothing is launched here. The transcript comes from the
pane host (`PaneHost::events`/`list`, the same interface the desktop's sidebar
uses; `crates/pane-host`), `get_messages` is its history through `resume.rs`,
and every record appended afterwards goes through `follow.rs`'s translator
into Pi's streaming events, so the desktop draws the turn in course as its
own. A prompt is typed into the pane (`PaneHost::send`), an abort presses Esc
(`PaneHost::keys`), and a pane waiting on a permission or a question is a
Pi `select` dialog answered with `PaneHost::answer` (`accept`, `session`,
`decline`, or the number of an option). A transcript has no `result` record:
the turn ends with a `system` `turn_duration` (or `stop_hook_summary`) or with
the pane's state going `done`.

The transcript's shape is the session's own: `user` records carry the
person's message (a subagent's `isSidechain` and `isMeta` records are another
thread and stay out) and the tool results, and `assistant` records arrive one
per content block under one message id, so each block is streamed and closed
by itself. When the pane names another transcript (`/clear`, a compaction) the
history is read again from that file.

A prompt that arrives while the pane works is typed into it anyway — Claude
Code queues typed input and sends it when the turn ends — and answered
`queued`, with no second `agent_start`. A record another part of Claude Code
wrote (`origin.kind` other than `human`: a `task-notification`, a peer's
hand-back) is never the person's message: its `<summary>` goes out as a
`notice` message, the app's one-line system row. A `queue-operation` record
(`enqueue`, `dequeue`, `remove`) keeps the app's `N queued` label right, and
the prompt's own `user` record drops it, so nothing stays counted twice.

### The desktop channel here

Follow mode serves the same `gentle-shell.desktop-rpc/v1` channel, built from
the transcripts instead of a process of ours: `get_commands` lists
`gentle:desktop`, a `/gentle:desktop <json>` prompt is answered from the
transcript (never typed into the pane) and its record goes out as the
`setWidget` request the app reads.

- **Subagents**: Claude Code writes each one beside the session's transcript,
  in `<session>/subagents/agent-<id>.jsonl` with an `agent-<id>.meta.json` that
  names the `toolUseId` behind it, its type, its model and whether it is
  finished; those files are tailed like the session transcript and build the
  thread with the same mapping the bridge uses, so `list_subagents` and
  `get_subagent_thread` answer for them (a subagent with no metadata file is
  not listed).
- **Jobs**: the tool result of a `Bash` call with `run_in_background: true`
  names the job (`Command running in background with ID: …`) and its output
  file, and the `task-notification` that follows carries the status and the
  `exit code`; `get_job_output` reads that file the way the bridge does.
- The permission methods are not advertised here: the mode belongs to the pane's
  Claude Code, not to this tab, and the app's picker keeps its own path.
