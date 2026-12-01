//! `rpc-check`: run any agent binary in Pi's RPC mode the way Gentle Shell's
//! app does it, and check the answers against `zanagsu/rpc-contract.md`.
//!
//! It starts the agent (`<program> --mode rpc`), sends the startup sequence the
//! app sends, optionally switches model, sends a short prompt and validates
//! every response field and every event field the app reads. One `OK`,
//! `FALLA` or `SKIP` line per point; exit code 1 when anything failed.
//!
//! Usage:
//!   rpc-check [--agent PATH] [--cwd DIR] [--model provider/id]
//!             [--prompt TEXT] [--timeout SECS] [--no-desktop] [--list-models]
//!
//! `--agent` defaults to `$GENTLE_SHELL_BIN`, then `gentle-shell` on `PATH`.

use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use pi_rpc::desktop_rpc::{self, DesktopRecord, SCHEMA};
use pi_rpc::{Record, Response, UiRequest, parse_record};
use serde_json::{Value, json};

/// Schema of the inner request the Desktop probe carries.
const DESKTOP_COMMAND: &str = "/gentle:desktop";

fn main() {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{}", Options::USAGE);
            return;
        }
        Err(error) => {
            eprintln!("rpc-check: {error}\n{}", Options::USAGE);
            std::process::exit(2);
        }
    };
    let report = Report::default();
    if let Err(error) = run(&options, &report) {
        report.fail("proceso", &error);
    }
    println!();
    println!(
        "{} puntos: {} OK, {} FALLA, {} SKIP",
        report.total(),
        report.ok.get(),
        report.failed.get(),
        report.skipped.get()
    );
    std::process::exit(if report.failed.get() == 0 { 0 } else { 1 });
}

/// The whole run: spawn, startup sequence, optional model switch, prompt.
fn run(options: &Options, report: &Report) -> Result<(), String> {
    let mut agent = Agent::spawn(options)?;
    println!("agente: {} --mode rpc", options.agent.display());
    println!("cwd: {}", options.cwd.display());
    println!();

    // ── the startup sequence `refresh_state` issues (rpc.rs:810-836).
    let state = startup_read(
        &mut agent,
        report,
        "get_state",
        json!({"type": "get_state"}),
    )?;
    check_model(report, "get_state model", &state["model"], false);

    let models = startup_read(
        &mut agent,
        report,
        "get_available_models",
        json!({"type": "get_available_models"}),
    )?;
    let list = models["models"].as_array();
    report.field(
        "get_available_models models[]",
        list.map(Vec::len).is_some(),
        "data.models no es un array",
    );
    if let Some(list) = list {
        report.ok(format!("get_available_models: {} modelos", list.len()));
        if let Some(first) = list.first() {
            check_model(report, "get_available_models models[0]", first, false);
        }
    }
    let names: Vec<String> = list
        .into_iter()
        .flatten()
        .filter_map(|model| {
            Some(format!(
                "{}/{}",
                model["provider"].as_str()?,
                model["id"].as_str()?
            ))
        })
        .collect();
    println!("   modelos: {}", names.join(", "));
    if options.list_models {
        return Ok(());
    }

    let levels = startup_read(
        &mut agent,
        report,
        "get_available_thinking_levels",
        json!({"type": "get_available_thinking_levels"}),
    )?;
    report.field(
        "get_available_thinking_levels levels[]",
        levels["levels"]
            .as_array()
            .is_some_and(|levels| levels.iter().all(Value::is_string)),
        "data.levels no es un array de strings",
    );

    let commands = startup_read(
        &mut agent,
        report,
        "get_commands",
        json!({"type": "get_commands"}),
    )?;
    check_commands(report, &commands);

    startup_read(
        &mut agent,
        report,
        "get_messages",
        json!({"type": "get_messages"}),
    )?;

    let stats = startup_read(
        &mut agent,
        report,
        "get_session_stats",
        json!({"type": "get_session_stats"}),
    )?;
    check_stats(report, &stats);

    if options.model.is_some() {
        set_model(&mut agent, options, report)?;
    }

    // ── Gentle Desktop's channel, which the app opens only when its command
    // is listed (rpc.rs:56-58, state.rs:531-556).
    if options.desktop {
        desktop_probe(&mut agent, report, &commands)?;
    } else {
        report.skip("gentle-shell.desktop-rpc/v1", "--no-desktop");
    }

    // ── one prompt, then the events a turn produces.
    prompt(&mut agent, options, report)?;

    agent.shutdown();
    Ok(())
}

/// A startup read: the response's own fields, then the data's.
fn startup_read(
    agent: &mut Agent,
    report: &Report,
    label: &str,
    command: Value,
) -> Result<Value, String> {
    let response = agent.request(command)?;
    report.field(
        format!("{label} response.id"),
        response.id.is_some(),
        "la respuesta no trae id",
    );
    report.field(
        format!("{label} response.command"),
        !response.command.is_empty(),
        "la respuesta no trae command",
    );
    report.field(
        format!("{label} response.success"),
        response.success,
        "success es false",
    );
    report.field(
        format!("{label} response.data"),
        response.data.is_object(),
        "data no es un objeto",
    );
    if response.success && response.data.is_object() {
        report.ok(format!("{label} response"));
    }
    Ok(response.data)
}

/// The `model` document `ModelInfo::parse` reads (state.rs:113-128): `id` is
/// the only field without a default.
fn check_model(report: &Report, label: &str, model: &Value, required: bool) {
    let id = model["id"].as_str().filter(|id| !id.is_empty());
    report.field(
        format!("{label}.id"),
        id.is_some() && id != Some("unknown"),
        "sin id utilizable: la app no muestra modelo",
    );
    // Defaulted by the app when absent: reported, never failed.
    for (field, defaulted) in [
        ("provider", "sin provider"),
        ("name", "sin name (la app usa el id)"),
        ("contextWindow", "sin contextWindow (0)"),
    ] {
        if model[field].is_null() || model[field] == Value::Null {
            if required {
                report.field(format!("{label}.{field}"), false, defaulted);
            } else {
                report.skip(format!("{label}.{field}"), defaulted);
            }
        } else {
            report.ok(format!("{label}.{field}"));
        }
    }
    if !model["input"].is_null() {
        report.field(
            format!("{label}.input"),
            model["input"]
                .as_array()
                .is_some_and(|input| input.iter().all(Value::is_string)),
            "input no es un array de strings",
        );
    }
}

/// What `refresh_commands` reads (rpc.rs:738-775): `name`, `description`,
/// and for skills `source` plus `sourceInfo.path`.
fn check_commands(report: &Report, data: &Value) {
    let Some(commands) = data["commands"].as_array() else {
        report.field(
            "get_commands commands[]",
            false,
            "data.commands no es un array",
        );
        return;
    };
    let mut missing = Vec::new();
    for command in commands {
        if command["name"].as_str().is_none_or(str::is_empty) {
            missing.push("name".to_string());
        }
        let is_skill = command["source"] == "skill";
        if is_skill && command["sourceInfo"]["path"].as_str().is_none() {
            missing.push(format!(
                "skill {} sin sourceInfo.path",
                command["name"].as_str().unwrap_or("?")
            ));
        }
    }
    report.field(
        "get_commands commands[].name",
        missing.is_empty(),
        &missing.join(", "),
    );
    report.ok(format!("get_commands: {} comandos", commands.len()));
    let desktop = commands
        .iter()
        .filter_map(|command| command["name"].as_str())
        .any(|name| name.trim_start_matches('/') == DESKTOP_COMMAND.trim_start_matches('/'));
    if desktop {
        report.ok("get_commands lista gentle:desktop (canal Gentle Desktop)");
    } else {
        report.skip(
            "get_commands lista gentle:desktop",
            "no lo lista: la app apaga el canal Desktop",
        );
    }
}

/// `get_session_stats`: `cost` and `contextUsage` (rpc.rs:905-940, and
/// `gentle_core::session_stats::rows`, core/src/session_stats.rs:30-40).
fn check_stats(report: &Report, data: &Value) {
    report.field(
        "get_session_stats cost",
        data["cost"].is_number(),
        "data.cost no es un número",
    );
    let usage = &data["contextUsage"];
    report.field(
        "get_session_stats contextUsage",
        usage.is_object(),
        "data.contextUsage no es un objeto",
    );
    if usage.is_object() {
        // The meter reads `percent`; a null percent is legitimate before the
        // first answer and makes the app estimate from the tokens instead.
        report.field(
            "get_session_stats contextUsage.percent",
            usage["percent"].is_null() || usage["percent"].is_number(),
            "percent no es número ni null",
        );
    }
}

/// `set_model` (rpc.rs:1015-1030): `provider` and `modelId`.
fn set_model(agent: &mut Agent, options: &Options, report: &Report) -> Result<(), String> {
    let Some(model) = options.model.as_deref() else {
        return Ok(());
    };
    let (provider, id) = model
        .split_once('/')
        .ok_or_else(|| format!("--model espera provider/id, no {model}"))?;
    let response = agent.request(json!({
        "type": "set_model",
        "provider": provider,
        "modelId": id,
    }))?;
    report.field(
        "set_model response.success",
        response.success,
        "el agente no cambió de modelo",
    );
    if response.success {
        report.ok(format!("set_model {model}"));
    }
    Ok(())
}

/// The app's first Desktop request: a prompt whose message is
/// `/gentle:desktop <json>`; the answer arrives as a `setWidget` record
/// (pi-rpc/src/desktop_rpc.rs:1-30, 995-1002).
fn desktop_probe(agent: &mut Agent, report: &Report, commands: &Value) -> Result<(), String> {
    let listed = commands["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| command["name"].as_str())
        .any(|name| name.trim_start_matches('/') == DESKTOP_COMMAND.trim_start_matches('/'));
    if !listed {
        report.skip(
            "gentle-shell.desktop-rpc/v1 capabilities",
            "el agente no lista gentle:desktop: la app no lo pregunta",
        );
        return Ok(());
    }
    let request = json!({
        "schema": SCHEMA,
        "requestId": CAPABILITIES_ID,
        "method": "capabilities",
        "params": {},
    });
    let response = agent.request(json!({
        "type": "prompt",
        "message": format!("{DESKTOP_COMMAND} {request}"),
    }))?;
    report.field(
        "desktop capabilities disposition",
        response.data["disposition"] == "handled",
        "el prompt no quedó handled: la app lo da por perdido",
    );
    match agent.desktop_response(CAPABILITIES_ID, Duration::from_secs(60)) {
        Some(response) => match response.capabilities() {
            Ok(capabilities) => {
                report.ok(format!(
                    "desktop capabilities: {} métodos, {} eventos",
                    capabilities.methods.len(),
                    capabilities.events.len()
                ));
                for method in [
                    desktop_rpc::DesktopMethod::Capabilities,
                    desktop_rpc::DesktopMethod::GetSnapshot,
                ] {
                    report.field(
                        format!("desktop capabilities ofrece {}", method.as_str()),
                        capabilities.supports(method),
                        "la app lo pide al arrancar",
                    );
                }
            }
            Err(error) => report.field("desktop capabilities record", false, &error.to_string()),
        },
        None => report.field(
            "desktop capabilities record",
            false,
            &format!(
                "no llegó una respuesta para {CAPABILITIES_ID} ({} widgets guardados; ¿el extension carga Desktop RPC?)",
                agent.widgets.len()
            ),
        ),
    }
    // The second request the app makes on a fresh channel (state.rs:600-640).
    match desktop_request(agent, SNAPSHOT_ID, "get_snapshot", json!({}))? {
        Some(response) => match response.snapshot() {
            Ok(snapshot) => report.ok(format!(
                "desktop get_snapshot: sequence {}",
                snapshot.sequence
            )),
            Err(error) => report.field("desktop get_snapshot", false, &error.to_string()),
        },
        None => report.field(
            "desktop get_snapshot",
            false,
            &format!("no llegó una respuesta para {SNAPSHOT_ID}"),
        ),
    }
    Ok(())
}

/// The two inner request ids this check uses.
const CAPABILITIES_ID: &str = "rpc-check-capabilities";
const SNAPSHOT_ID: &str = "rpc-check-snapshot";

/// One Desktop request over the prompt channel; the record it answers with.
fn desktop_request(
    agent: &mut Agent,
    request_id: &str,
    method: &str,
    params: Value,
) -> Result<Option<desktop_rpc::DesktopResponse>, String> {
    let request = json!({
        "schema": SCHEMA,
        "requestId": request_id,
        "method": method,
        "params": params,
    });
    agent.request(json!({
        "type": "prompt",
        "message": format!("{DESKTOP_COMMAND} {request}"),
    }))?;
    Ok(agent.desktop_response(request_id, Duration::from_secs(60)))
}

/// A prompt and the turn's events: `send_prompt_with` (rpc.rs:1290-1345) reads
/// `data.disposition`; `Transcript::apply` (core/src/transcript.rs:267-420)
/// reads the events.
fn prompt(agent: &mut Agent, options: &Options, report: &Report) -> Result<(), String> {
    let response = agent.request(json!({
        "type": "prompt",
        "message": options.prompt,
    }))?;
    report.field(
        "prompt response.data.disposition",
        response.data["disposition"].is_string(),
        "data.disposition no es un string",
    );
    if response.data["disposition"] == "handled" {
        report.skip(
            "prompt arranca un turno",
            "disposition handled: el prompt lo atendió una extensión, no un turno",
        );
        return Ok(());
    }
    report.ok(format!(
        "prompt disposition {}",
        response.data["disposition"]
    ));

    let seen = agent.collect_turn(Duration::from_secs(options.timeout), report);
    for (label, present) in [
        ("evento agent_start", seen.agent_start),
        ("evento message_start (assistant)", seen.message_start),
        ("evento message_end (assistant)", seen.message_end),
        ("evento agent_settled", seen.settled),
    ] {
        report.field(
            label,
            present,
            "no llegó: la app no cerraría el turno ni dibujaría la respuesta",
        );
    }
    // Streaming is the provider's: a model that answers in one go sends no
    // `message_update`, and the text still arrives in `message_end`.
    if seen.message_update {
        report.ok("evento message_update (text/thinking delta)");
    } else {
        report.skip(
            "evento message_update",
            "el modelo no hizo streaming: el texto llega en message_end",
        );
    }
    if options.tools {
        report.skip("evento tool_execution_*", "el chequeo no pide herramientas");
    }
    Ok(())
}

#[derive(Default)]
struct Seen {
    agent_start: bool,
    message_start: bool,
    message_update: bool,
    message_end: bool,
    settled: bool,
}

/// The agent process and the records it writes.
struct Agent {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Item>,
    next_id: u64,
    /// Extension UI requests not asked for yet (the Desktop widget).
    widgets: Vec<UiRequest>,
    /// Records seen while waiting for a response, kept for the report.
    events: usize,
}

enum Item {
    Record(Box<Record>),
    Closed,
    Stderr(String),
}

impl Agent {
    fn spawn(options: &Options) -> Result<Self, String> {
        let mut child = Command::new(&options.agent)
            .arg("--mode")
            .arg("rpc")
            // What the app sets for a tab (pi-rpc/src/launch.rs:340-344):
            // Gentle Shell only publishes Desktop RPC under an interactive
            // host, so without it the channel is absent.
            .env("GENTLE_SHELL_INTERACTIVE_HOST", "1")
            .current_dir(&options.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("no se pudo lanzar {}: {error}", options.agent.display()))?;
        let stdin = child.stdin.take().ok_or("stdin no disponible")?;
        let stdout = child.stdout.take().ok_or("stdout no disponible")?;
        let stderr = child.stderr.take().ok_or("stderr no disponible")?;
        let (tx, rx) = channel();
        let out = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let record = match parse_record(line.as_bytes()) {
                    Ok(Record::Empty) => continue,
                    Ok(record) => record,
                    Err(error) => {
                        let _ = out.send(Item::Stderr(format!("registro ilegible: {error}")));
                        continue;
                    }
                };
                if out.send(Item::Record(Box::new(record))).is_err() {
                    return;
                }
            }
            let _ = out.send(Item::Closed);
        });
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                let _ = tx.send(Item::Stderr(line));
            }
        });
        Ok(Self {
            child,
            stdin: Some(stdin),
            rx,
            next_id: 1,
            widgets: Vec::new(),
            events: 0,
        })
    }

    /// Write one command with a fresh `id` (the transport's rule,
    /// pi-rpc/src/lib.rs:191-200) and return the response whose `id` matches.
    fn request(&mut self, mut command: Value) -> Result<Response, String> {
        let id = format!("gs-{}", self.next_id);
        self.next_id += 1;
        command["id"] = Value::String(id.clone());
        let line = serde_json::to_string(&command).map_err(|error| error.to_string())?;
        let stdin = self
            .stdin
            .as_mut()
            .ok_or("el agente ya no acepta comandos")?;
        writeln!(stdin, "{line}").map_err(|error| format!("no se pudo escribir: {error}"))?;
        stdin.flush().map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{id} sin respuesta"));
            }
            match self.rx.recv_timeout(left) {
                Ok(Item::Record(record)) => match *record {
                    Record::Response(response) if response.id.as_deref() == Some(id.as_str()) => {
                        return Ok(response);
                    }
                    Record::Response(response) => {
                        return Err(format!("respuesta con otro id: {response:?}"));
                    }
                    Record::Ui(request) => self.widgets.push(request),
                    Record::Event(_) => self.events += 1,
                    Record::Empty => {}
                },
                Ok(Item::Stderr(line)) => eprintln!("  stderr: {line}"),
                Ok(Item::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("el agente terminó antes de responder {id}"));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Wait for a `setWidget` request with the Desktop widget key.
    /// Wait for the Desktop widget record that answers `request_id`. Pushed
    /// events (`session_snapshot`, `permission_mode_changed`, …) arrive on
    /// the same widget and are not this request's answer: the app correlates
    /// by the inner `requestId` only (pi-rpc/src/desktop_rpc.rs:1-30).
    fn desktop_response(
        &mut self,
        request_id: &str,
        timeout: Duration,
    ) -> Option<desktop_rpc::DesktopResponse> {
        // A record that arrived while another command's response was awaited.
        if let Some(response) = self.take_desktop(request_id) {
            return Some(response);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match self.rx.recv_timeout(left) {
                Ok(Item::Record(record)) => match *record {
                    Record::Ui(request) => {
                        self.widgets.push(request);
                        if let Some(response) = self.take_desktop(request_id) {
                            return Some(response);
                        }
                    }
                    Record::Event(_) => self.events += 1,
                    Record::Response(_) => {}
                    Record::Empty => {}
                },
                Ok(Item::Stderr(line)) => eprintln!("  stderr: {line}"),
                Ok(Item::Closed) | Err(_) => return None,
            }
        }
    }

    /// Take the Desktop response for `request_id` out of the stashed widgets.
    fn take_desktop(&mut self, request_id: &str) -> Option<desktop_rpc::DesktopResponse> {
        let mut found = None;
        self.widgets.retain(|request| {
            if found.is_some() {
                return true;
            }
            match desktop_rpc::decode_widget(request) {
                Ok(Some(DesktopRecord::Response(response)))
                    if response.request_id() == Some(request_id) =>
                {
                    found = Some(response);
                    false
                }
                _ => true,
            }
        });
        found
    }
    /// Read events until `agent_settled`, validating each one's fields as it
    /// arrives.
    fn collect_turn(&mut self, timeout: Duration, report: &Report) -> Seen {
        let mut seen = Seen::default();
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                report.field("turno", false, "el turno no terminó dentro del plazo");
                return seen;
            }
            match self.rx.recv_timeout(left) {
                Ok(Item::Record(record)) => match *record {
                    Record::Event(event) => {
                        self.validate_event(&event, report, &mut seen);
                        if event["type"] == "agent_settled" {
                            return seen;
                        }
                    }
                    Record::Ui(request) => self.widgets.push(request),
                    Record::Response(response) => {
                        report.field("respuesta inesperada", false, &format!("{response:?}"))
                    }
                    Record::Empty => {}
                },
                Ok(Item::Stderr(line)) => eprintln!("  stderr: {line}"),
                Ok(Item::Closed) | Err(_) => {
                    report.field("turno", false, "el agente terminó durante el turno");
                    return seen;
                }
            }
        }
    }

    /// One event against what `Transcript::apply` and `handle_event` read
    /// (core/src/transcript.rs:267-420, crates/app/src/features/session/events.rs:82-176).
    fn validate_event(&mut self, event: &Value, report: &Report, seen: &mut Seen) {
        self.events += 1;
        let kind = event["type"].as_str().unwrap_or("");
        match kind {
            "agent_start" => {
                seen.agent_start = true;
                report.ok("evento agent_start");
            }
            "agent_settled" => {
                seen.settled = true;
                report.ok("evento agent_settled");
            }
            "message_start" => {
                if event["message"]["role"] == "assistant" {
                    seen.message_start = true;
                }
                report.field(
                    "message_start message.role",
                    event["message"]["role"].is_string(),
                    "sin role: la app no sabe qué empezó",
                );
            }
            "message_update" => {
                let update = &event["assistantMessageEvent"];
                let kind = update["type"].as_str().unwrap_or("");
                if matches!(kind, "text_delta" | "thinking_delta") {
                    seen.message_update = true;
                }
                report.field(
                    "message_update assistantMessageEvent.type",
                    !kind.is_empty(),
                    "sin tipo de delta",
                );
                if matches!(kind, "text_delta" | "thinking_delta") {
                    report.field(
                        "message_update assistantMessageEvent.delta",
                        update["delta"].is_string(),
                        "un delta sin `delta` string",
                    );
                }
            }
            "message_end" => {
                let role = event["message"]["role"].as_str().unwrap_or("");
                if role == "assistant" {
                    seen.message_end = true;
                    report.field(
                        "message_end message.content",
                        event["message"]["content"].is_array()
                            || event["message"]["content"].is_string(),
                        "sin content: la respuesta no se dibuja",
                    );
                    if !event["message"]["stopReason"].is_null() {
                        report.field(
                            "message_end message.stopReason",
                            event["message"]["stopReason"].is_string(),
                            "stopReason no es un string",
                        );
                    }
                }
            }
            "tool_execution_start" => {
                report.field(
                    "tool_execution_start toolCallId",
                    event["toolCallId"].is_string(),
                    "sin toolCallId",
                );
                report.field(
                    "tool_execution_start toolName",
                    event["toolName"].is_string(),
                    "sin toolName",
                );
                report.field(
                    "tool_execution_start args",
                    event["args"].is_object(),
                    "sin args",
                );
            }
            "tool_execution_update" => {
                report.field(
                    "tool_execution_update toolCallId",
                    event["toolCallId"].is_string(),
                    "sin toolCallId",
                );
                report.field(
                    "tool_execution_update partialResult.content",
                    event["partialResult"]["content"].is_array()
                        || event["partialResult"]["content"].is_string(),
                    "sin content parcial",
                );
            }
            "tool_execution_end" => {
                report.field(
                    "tool_execution_end toolCallId",
                    event["toolCallId"].is_string(),
                    "sin toolCallId",
                );
                report.field(
                    "tool_execution_end result.content",
                    event["result"]["content"].is_array() || event["result"]["content"].is_string(),
                    "sin content: el resultado no se dibuja",
                );
                report.field(
                    "tool_execution_end result.details",
                    !event["result"]["details"].is_null(),
                    "sin details",
                );
            }
            "queue_update" => {
                report.field(
                    "queue_update steering/followUp",
                    event["steering"].is_array() && event["followUp"].is_array(),
                    "sin los dos arrays de la cola",
                );
            }
            "session_info_changed" => {
                report.field(
                    "session_info_changed name",
                    event["name"].is_null() || event["name"].is_string(),
                    "name no es string",
                );
            }
            "thinking_level_changed" => {
                report.field(
                    "thinking_level_changed level",
                    event["level"].is_string(),
                    "sin level",
                );
            }
            "compaction_end" => {
                report.field(
                    "compaction_end result",
                    event["errorMessage"].is_string() || event["result"].is_object(),
                    "sin result ni errorMessage",
                );
            }
            "extension_error" => {
                report.field(
                    "extension_error event/error",
                    event["event"].is_string() && event["error"].is_string(),
                    "sin event o error",
                );
            }
            // Every other type is ignored by the app on purpose.
            _ => {}
        }
    }

    fn shutdown(&mut self) {
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `OK`/`FALLA`/`SKIP` lines and their totals.
#[derive(Default)]
struct Report {
    ok: Cell<u32>,
    failed: Cell<u32>,
    skipped: Cell<u32>,
}

impl Report {
    fn total(&self) -> u32 {
        self.ok.get() + self.failed.get() + self.skipped.get()
    }

    fn ok(&self, label: impl AsRef<str>) {
        self.ok.set(self.ok.get() + 1);
        println!("OK    {}", label.as_ref());
    }

    fn skip(&self, label: impl AsRef<str>, why: &str) {
        self.skipped.set(self.skipped.get() + 1);
        println!("SKIP  {}: {why}", label.as_ref());
    }

    fn field(&self, label: impl AsRef<str>, ok: bool, why: &str) {
        if ok {
            self.ok(label);
        } else {
            self.fail(label, why);
        }
    }

    fn fail(&self, label: impl AsRef<str>, why: &str) {
        self.failed.set(self.failed.get() + 1);
        println!("FALLA {}: {why}", label.as_ref());
    }
}

struct Options {
    agent: std::path::PathBuf,
    cwd: std::path::PathBuf,
    model: Option<String>,
    prompt: String,
    timeout: u64,
    desktop: bool,
    list_models: bool,
    /// Whether the prompt would exercise tools (the check keeps it off).
    tools: bool,
}

impl Options {
    const USAGE: &'static str = "\
uso: rpc-check [--agent PATH] [--cwd DIR] [--model provider/id]
               [--prompt TEXT] [--timeout SECS] [--no-desktop] [--list-models]";

    fn parse(args: impl Iterator<Item = String>) -> Result<Option<Self>, String> {
        let mut options = Self {
            agent: default_agent(),
            cwd: std::env::temp_dir(),
            model: None,
            prompt: "Reply with exactly: ok".to_string(),
            timeout: 120,
            desktop: true,
            list_models: false,
            tools: false,
        };
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            let mut value = |flag: &str| -> Result<String, String> {
                args.next()
                    .ok_or_else(|| format!("{flag} necesita un valor"))
            };
            match arg.as_str() {
                "--agent" => options.agent = value("--agent")?.into(),
                "--cwd" => options.cwd = value("--cwd")?.into(),
                "--model" => options.model = Some(value("--model")?),
                "--prompt" => options.prompt = value("--prompt")?,
                "--timeout" => {
                    options.timeout = value("--timeout")?
                        .parse()
                        .map_err(|_| "--timeout espera segundos".to_string())?
                }
                "--no-desktop" => options.desktop = false,
                "--list-models" => options.list_models = true,
                "-h" | "--help" => return Ok(None),
                other => return Err(format!("argumento desconocido: {other}")),
            }
        }
        Ok(Some(options))
    }
}

/// `$GENTLE_SHELL_BIN`, else `gentle-shell` (the app reads the same variable,
/// pi-rpc/src/launch.rs:370).
fn default_agent() -> std::path::PathBuf {
    std::env::var_os("GENTLE_SHELL_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "gentle-shell".into())
}
