# The RPC contract the app expects from an agent binary

Everything here comes from the code: `crates/pi-rpc` (transport) and
`crates/app/src/features/session` (what a tab sends and reads). Line numbers are
for the `cd-contrato` branch. This is the contract a foreign binary such as
`gsg-claude-direct` has to satisfy to appear in a tab: the app talks to it
exactly as it talks to `gentle-shell --mode rpc`.

Two rules the app never breaks:

1. Every command is one JSON object per line on stdin, and it carries an `id`
   the transport assigns (`gs-1`, `gs-2`, …) — `pi-rpc/src/lib.rs:191-200`.
   Every answer to a command is a `response` record with that same `id`; a
   `response` that never comes leaves the caller waiting until the app's own
   timeout, and stdout closing makes every waiter fail with "gentle-shell
   exited before answering" (`pi-rpc/src/lib.rs:173-189`).
2. A record is classified only by its `type` (`pi-rpc/src/record.rs:135-146`):
   `response`, `extension_ui_request`, anything else is a session event.

## 1. Launch

The tab starts `spec.program` (the profile's `agent_command`, or
`~/.local/bin/gentle-shell`) with:

| Argument | Where | Notes |
| --- | --- | --- |
| `--mode rpc` | `pi-rpc/src/launch.rs:319` | Mandatory: this is the switch to JSONL on stdin/stdout |
| `--append-system-prompt <file>` | `launch.rs:322-326` | The host's instructions file (gentle-shell passes it to pi). A foreign binary may ignore it, but must not fail on it |
| `--extension <file>` | `launch.rs:328-332` | The host's pi extension (generative UI). Same: accept or ignore |
| `--session <path>` | `lifecycle.rs:469` | Only when a tab resumes a conversation: the conversation is opened by the launch, not by a later `switch_session` |

Environment: `GENTLE_SHELL_INTERACTIVE_HOST=1` (`launch.rs:335-336`) plus the
launcher's own environment. This variable is not cosmetic: Gentle Shell's
extension only publishes Desktop RPC when it is set (verified: without it, the
same `/gentle:desktop` prompt answers `handled` and no widget record ever
arrives). The app also passes `GENTLE_SHELL_GPUI_*` canvas variables for design
work.

stdin closes on shutdown; on Unix the app also sends SIGTERM to the process
group, and keeps stdin open meanwhile so the backend can stop its own children
(`pi-rpc/src/lib.rs:241-270`). stdout must stay valid JSON lines until exit;
stderr is diagnostics only and never parsed (`lib.rs:302-330`).

## 2. Startup sequence, in the order the app issues it

`start()` → backend ready → `refresh_state()` (`rpc.rs:812-836`), which issues,
without waiting for one answer before the next:

| # | Command | Sent from | Read from the answer |
| --- | --- | --- | --- |
| 1 | `{"type":"get_state"}` | `rpc.rs:814` | `data.model` (see `ModelInfo::parse`, `state.rs:113-128`: `id`, `provider`, `name`, `contextWindow`, `reasoning`, `input`), `data.thinkingLevel` (string, default `"off"`), `data.sessionName` (string\|null), `data.sessionFile` (string\|null), `data.autoCompactionEnabled` (bool) |
| 2 | `{"type":"get_available_models"}` | `rpc.rs:777-793` | `data.models[]`, each as above; `id == "unknown"` is dropped |
| 3 | `{"type":"get_available_thinking_levels"}` | `rpc.rs:978-995` | `data.levels[]` (strings; an empty list keeps the last one) |
| 4 | `{"type":"get_commands"}` | `rpc.rs:739-775` | `data.commands[].name`, `.description`, and for `source == "skill"` `sourceInfo.path` (a `SKILL.md` or the skill folder) |
| 5 | `{"type":"get_messages"}` | `rpc.rs:828-836` | `data.messages[]` in pi's persisted shape (role `user`/`assistant`/`toolResult`/`custom`/`bashExecution`). See `Transcript::load_messages`, `crates/core/src/transcript.rs:501-556` |
| 6 | `{"type":"get_session_stats"}` | `rpc.rs:907-940` | `data.cost` (number), `data.contextUsage.percent` (number\|null; `tokens`/`contextWindow` are used too) |
| 7 | Desktop `capabilities` (a `prompt`, §5) | `state.rs:531-556` | Only when step 4 listed `gentle:desktop` |
| 8 | Desktop `get_snapshot` (a `prompt`) | `state.rs:600-640` | Straight after capabilities answer |
| 9 | Desktop `get_config`/`get_profile_binding`/model default | `rpc.rs:300-330`, `state.rs:1005-1060` | Only if the peer advertised the methods |

`get_commands` is the gate for everything Desktop: Pi's own command list decides
whether a Desktop record may ever be sent (`rpc.rs:56-58`,
`state.rs:404-411`).

## 3. Sending a prompt

`send_prompt_with` (`rpc.rs:1274-1345`) builds it in
`attachments::prompt_command` (`attachments.rs:201-210`):

```json
{"id":"gs-7","type":"prompt","message":"<text>",
 "images":[{"type":"image","data":"<base64>","mimeType":"image/png"}],
 "streamingBehavior":"steer"}
```

`images` only when the prompt carries attachments; `streamingBehavior: "steer"`
only when a turn is already running. What the tab reads from the `prompt`
answer is only `data.disposition`:

- `"handled"`: an extension command consumed the prompt, no turn started
  (`rpc.rs:1319-1325`, `rpc.rs:1361-1380`). For a `/`-slash prompt that is not
  `handled`, the tab shows a warning ("Is gentle-pi up to date?").
- anything else (`"started"` from pi): a turn started, and the tab expects
  events until `agent_settled`.
- a failed (`success:false`) response or a vanished process: the tab marks the
  reply as failed and shows the error text (`rpc.rs:1315-1320`).

## 4. Everything else a tab can send

| Command | Fields | Sent from | What the app does with the answer |
| --- | --- | --- | --- |
| `set_model` | `provider`, `modelId` | `rpc.rs:1015-1030` | `success` only; no data read |
| `set_thinking_level` | `level` | `view/effort.rs:161` | `success` only |
| `abort` | — | `rpc.rs:1046` | `success` only |
| `clear_queue` | — | `rpc.rs:1045` | ignored, sent before `abort` |
| `abort_bash` | — | `rpc.rs:1037` | `success` only |
| `bash` | `command`, `excludeFromContext` | `submit.rs:270` | The `!command` card is settled by `bash_execution_update` events, not by this answer |
| `compact` | `customInstructions` (optional) | `rpc.rs:1187-1204` | `success` only; the result arrives as `compaction_end` |
| `set_auto_compaction` | `enabled` | `rpc.rs:1207-1215` | `success` only |
| `new_session` | — | `rpc.rs:1055` | `data.cancelled != true` means a new conversation; the tab then re-runs the startup sequence |
| `clone` | — | `submit.rs:363` | same as `new_session` |
| `switch_session` | `sessionPath` | `rpc.rs:1096` | `data.cancelled != true` |
| `set_session_name` | `name` | `rpc.rs:1131` | `success` only |
| `get_last_assistant_text` | — | `rpc.rs:1217-1225` | `data.text` (string; empty is a warning) |
| `export_html` | `outputPath` | `rpc.rs:1256-1270` | `data.path` (string; defaults to the requested path) |
| `get_fork_messages` | — | `fork.rs:124` | `data.messages[]` with `entryId` per entry |
| `fork` | `entryId` | `fork.rs:216` | `success` only |

## 5. `extension_ui_request` records

Read by `pi-rpc/src/record.rs:36-100`:

```json
{"type":"extension_ui_request","id":"u1","timeout":1000,
 "method":"select","title":"…","options":["…"]}
```

Methods the app reads: `select`, `confirm`, `input`, `editor` (dialogs, answered
with `extension_ui_response`), `notify` (`message`, `notifyType`), `setStatus`
(`statusKey`, `statusText`), `setWidget` (`widgetKey`, `widgetLines`,
`widgetPlacement`), `setTitle` (`title`), `set_editor_text` (`text`). Anything
else decodes to `Unknown` and is ignored. Answers are written by
`PiProcess::respond_ui` (`lib.rs:208-219`): `{"type":"extension_ui_response",
"id":…,"value":"…"}` for `input`, `{"…","confirmed":bool}` for `select`/`confirm`,
`{"…","cancelled":true}` to dismiss. An `id` that never answers leaves the
agent-side dialog hanging until its `timeout`.

The widget key `gentle-desktop-rpc` is special: its single `widgetLines[0]` is a
Desktop record and is correlated, never stored as a widget
(`state.rs:412-417`, `pi-rpc/src/desktop_rpc.rs:4115-4132`).

### Desktop RPC is a prompt, not a command

Each Desktop call is a normal `prompt` whose message is
`/gentle:desktop <json>` (`desktop_rpc.rs:165-170`, `desktop_rpc.rs:995-1002`):

```json
{"id":"gs-3","type":"prompt","message":"/gentle:desktop {\"schema\":\"gentle-shell.desktop-rpc/v1\",\"requestId\":\"desktop-1\",\"method\":\"capabilities\",\"params\":{}}"}
```

The prompt answer must be `data.disposition == "handled"` (only that means the
request was accepted); the domain answer arrives separately as a `setWidget`
record with key `gentle-desktop-rpc`, decoded as
`{"requestId":…,"ok":true,"data":{…}}` or `{"requestId":…,"ok":false,"error":{…}}`.
Correlation is by the inner `requestId` only — the transport `id` never
identifies a Desktop request (`desktop_rpc.rs:1-30`). Pushed events share the
same widget (`seq`, `event`, `data`).

Desktop answers are expected within 10 s (30 s for the slow reads:
`list_sessions`, `switch_session`, `get_usage_stats`, `get_update_status`,
`get_status`) — `rpc.rs:30-58`.

## 6. Events: what the app reads

`Transcript::apply` (`crates/core/src/transcript.rs:267-420`) plus
`handle_event` (`crates/app/src/features/session/events.rs:82-176`). Unknown
types are ignored on purpose; a missing field reads as its default, so the table
marks what a real answer must carry.

| Event | Fields read | Effect |
| --- | --- | --- |
| `agent_start` | — | Turn running |
| `agent_settled` | — | **The app ends the turn only here**: settles tools, refreshes stats and git, fires the "turn ended" alert (`transcript.rs:273-281`, `events.rs:166-186`). `agent_end` alone does not settle a turn (pi docs: retries, steering or compaction can still follow) |
| `message_start` | `message.role`, `message.content` (string or blocks) | `user` and `assistant` items; assistant blocks are `text`/`thinking`/`toolCall` |
| `message_update` | `assistantMessageEvent.type` (`text_start`/`text_delta`/`text_end`/`thinking_start`/`thinking_delta`/`thinking_end`/`toolcall_start`), `.contentIndex`, `.delta`, `.content`; `usage` | Live streaming. A provider that does not stream sends none and the text still arrives in `message_end` |
| `message_end` | `message.role`, `message.content`, `message.stopReason` (`error`/`aborted`), `message.errorMessage`, `message.usage`; for `role: custom`: `display`, `customType`, `details` | Final blocks, error line for the bubble |
| `tool_execution_start` | `toolCallId`, `toolName`, `args` | Tool card; `bash`/`bash_background`/`monitor` args are read for device and web intents |
| `tool_execution_update` | `toolCallId`, `partialResult.content[]`, `partialResult.details` | Partial output; a `gentle_ui` surface is drawn from `details` |
| `tool_execution_end` | `toolCallId`, `toolName`, `result.content[]`, `result.details`, `isError`, `durationMs` | Final card; `todo` results become the task list, `bash` output is scanned for a loopback URL |
| `queue_update` | `steering[]`, `followUp[]` | Composer's queue count |
| `compaction_start` / `compaction_end` | `aborted`, `success`, `errorMessage`, `result.tokensBefore`, `result.estimatedTokensAfter` | Context meter and notices |
| `session_replaced` (zanagsu, followed pane) | `messages[]` (the new conversation, as `get_messages` answers) | The chat reloads: the pane moved to another transcript (`/clear`, a resume) |
| `session_info_changed` | `name` | Tab title |
| `thinking_level_changed` | `level` | Effort slider |
| `bash_execution_update` | `delta` | Live `!command` output |
| `auto_retry_start` / `auto_retry_end` | `attempt`, `maxAttempts`, `errorMessage`, `success`, `finalError` | Warning/error notices |
| `extension_error` | `event`, `error` | Error notice |
| Desktop events (`session_snapshot`, `permission_mode_changed`, `agents_changed`, `config_changed`, `review_mode_changed`, `design_canvas`, …) | `seq`, `event`, `data` | Only after the channel is ready and only for what capabilities advertise (`state.rs:620-700`) |

## 7. When the agent does not publish Desktop RPC

Two different cases, both handled by the app without breaking the tab.

**`get_commands` does not list `gentle:desktop`** (`state.rs:531-556`): the
channel goes to `Step::Unavailable`, nothing Desktop is ever sent (a Desktop
`prompt` would otherwise reach pi as raw JSON in the conversation), and the tab
shows once:

> This Gentle Shell does not provide Gentle Desktop. Update gentle-pi, then
> reload the tab. (`state.rs:384-390`)

**The extension is there but its `capabilities` fail** (bad schema, unexpected
`command`/`widget`, malformed data): same shutdown, reported as "capabilities
could not be read; its channel stays off in this tab" (`state.rs:393-400`,
`state.rs:1370-1380`).

What stays off, and what the tab does instead — every item is gated by
`Capabilities::require`, never by a version (`desktop_rpc.rs:1386-1412`):

| Feature | Without Desktop RPC |
| --- | --- |
| Permission mode picker | `permission.without_desktop()` (`rpc.rs:762-766`) → the legacy path: save `permission-mode.json` and restart the backend on the same conversation (`lifecycle.rs:200-260`) |
| Profiles screen' config stores | `config_support()` is `Legacy` (`rpc.rs:415-437`) → the screen edits the files directly |
| Applying a saved profile | `profile_apply_supported()` false (`rpc.rs:455-462`) → the screen applies it itself |
| Clearing a session's profile binding | `binding_clear_supported()` false (`rpc.rs:494-500`) → sends `/gentle:profiles clear` as a prompt |
| `list_sessions` / `switch_session` / `get_usage_stats` / `get_update_status` / `list_agent_definitions` / `get_status` / `get_background_subagents` / `get_auth_status` / `reload_credentials` | `reads_support()` is `Legacy` (`state.rs:1105-1120`) → each screen keeps its own path: session files on disk, the app's own updater, agent files in `~/.pi`, restart-on-sign-in |
| Subagents and background jobs lists, `cancel_*` | empty lists, no cancel button (`state.rs:754-770`) |
| Subscription usage / plan limits | the Usage screen's legacy signals; the chip says "Plan limits need Gentle Shell 4.8.0 or newer" (`view/plan_limits.rs:27`) |
| Design canvas | the legacy path: `notify` text and `gentle_design` tool results (`state.rs:3060-3080`, `events.rs:147-160`) |
| Review mode switch | absent; the screen keeps its own controls (`state.rs/desktop/review.rs:1-30`) |
| Session feed sections (todo island, context meter from `session_snapshot`) | the tool results and `get_session_stats` only (`state.rs/desktop/sections.rs:1-40`) |
| Model default from the agent home | none; the model picker keeps Pi's current model |

## 8. Is there a minimum version check a foreign binary would fail?

No. The app never compares version numbers to decide what to send:

- `--version` is run only for display: `backend_version` (`launch.rs:814-818`)
  parses `gentle-shell X.Y.Z` from stdout, and the tab shows it in the window
  (`lifecycle.rs:487-505`). A backend that answers nothing simply shows no
  version; nothing is refused.
- Every optional method is negotiated through `capabilities.methods` before it
  is sent (`desktop_rpc.rs:1386-1412`), and the two items that are not
  negotiable (`capabilities`, `get_snapshot`) are also advertised.
- The only "version" wording in the UI is the plan-limits line above, which is
  shown when `get_subscription_usage` is not advertised — capability, not
  version.

So a foreign binary passes as long as it answers the sequence in §2 with the
fields listed, streams the events in §6, and — if it wants the Desktop extras —
answers `/gentle:desktop` with `disposition: "handled"` plus the widget records.

## 9. Checking a binary against this contract

`crates/rpc-check` does exactly the above against any agent binary:

```bash
cargo build -p rpc-check
./target/debug/rpc-check --agent "$(readlink -f ~/.local/bin/gentle-shell)" \
  --cwd "$(mktemp -d)" --model claude-bridge/claude-haiku-4-5 \
  --prompt "Reply with exactly: ok"
```

It spawns `<agent> --mode rpc` with `GENTLE_SHELL_INTERACTIVE_HOST=1`, sends the
startup sequence in §2, the optional `set_model`, the Desktop `capabilities` and
`get_snapshot` probes, then one prompt, and prints `OK`/`FALLA`/`SKIP` per field
and per event. Exit code 1 when any point failed. Notes:

- It sets `GENTLE_SHELL_INTERACTIVE_HOST=1` because without it the Desktop
  channel does not exist at all — a bridge binary must behave the same either
  way, but the contract is only testable with it.
- A model that does not stream makes the `message_update` point a `SKIP`, not a
  failure: the text still arrives in `message_end`.
