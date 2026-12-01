# `gsg-claude-direct`

A bridge that speaks Pi's RPC on stdio and runs Claude Code behind it, so a
`claude` app profile can point `agent_command` here and the tab shows Claude
Code with no UI change.

- `main.rs`: the app's launch arguments (`--mode rpc`, `--version`, folder) and the entry point.
- `bridge.rs`: the RPC loop — commands, responses, events, and the `claude` process lifecycle.
- `map.rs`: Claude Code `stream-json` records turned into Pi events, tested against `fixtures/`.
- `models.rs`: the models and thinking levels reported to the app.

## What a turn does

`prompt` writes one user message on the `claude` process's stdin
(`-p --input-format stream-json --output-format stream-json --verbose
--include-partial-messages`); the process stays alive between turns. After an
abort or a `set_model`/`set_thinking_level` the process is dropped and the next
turn comes back with `--resume <session id>`, so the conversation survives.

## Environment

| Variable | Meaning |
| --- | --- |
| `GSG_CLAUDE_BIN` | The `claude` program (default `claude`). |
| `GSG_CLAUDE_PERMISSION_MODE` | `--permission-mode` for every launch (default `bypassPermissions`). |
| `GSG_CLAUDE_ARGS` | Extra arguments, split on whitespace (e.g. `--model claude-haiku-5-5`); its `--model` is the one reported to the app. |
| `GSG_CLAUDE_MODEL` | Model when no `--model` was given. |

## Not done yet

- **Interactive permissions**: Claude Code runs in one fixed permission mode;
  a tool asking for permission is not forwarded to the app as an
  `extension_ui_request`. The bridge has no permission dialog: that is the next
  phase, and it is why `GSG_CLAUDE_PERMISSION_MODE` defaults to
  `bypassPermissions`.
- `get_commands` answers empty (Claude Code's slash commands are not listed),
  and `compact`, `export_html`, `switch_session` and `abort_bash` answer
  `success:false`.
- Per-message cost is reported as zero; the run's cost arrives in `agent_end`
  and `get_session_stats`.
- `abort` asks Claude Code to interrupt and drops the process if the turn does
  not close within 4 s.
