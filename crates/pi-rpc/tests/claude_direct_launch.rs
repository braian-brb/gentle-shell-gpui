//! zanagsu: the `claude` app profile launches a foreign agent.
//!
//! `features::app_profile` points `GENTLE_SHELL_BIN` at `gsg-claude-direct`
//! and sets `GSG_AGENT_KIND=claude`; this drives the real launch path
//! ([`pi_rpc::resolve_backend`] → [`pi_rpc::PiProcess::spawn`]) with a fake
//! bridge in place of that binary, and checks the app talks to it: the RPC
//! args, no Pi-only flags, a request answered and an event received. Then
//! the same launch without the kind keeps Pi's own flags.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use pi_rpc::PiProcess;
use serde_json::json;

/// A fresh temp dir per run (the fake bridge logs there).
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "gsg-claude-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fake `gsg-claude-direct`: notes how it was launched, emits
/// `agent_start`, answers every request with a minimal response, and stays
/// up until its stdin closes (as the real bridge does).
fn fake_bridge(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let script = r#"#!/bin/sh
log='LOGPATH'
printf '%s\n' "$*" > "$log"
printf '{"type":"agent_start"}\n'
while read -r line; do
printf '%s\n' "$line" >> "$log"
id=$(printf '%s' "$line" | tr ',' '\n' | grep '"id"' | cut -d'"' -f4)
printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"model":null}}\n' "$id"
done
"#
    .replace("LOGPATH", &dir.join("log").display().to_string());
    let program = dir.join("gsg-claude-direct");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

fn log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("log")).unwrap_or_default()
}

/// One test: both halves mutate this process's environment.
#[test]
fn a_claude_profile_launches_its_bridge_without_pi_flags() {
    let dir = temp_dir("launch");
    let bridge = fake_bridge(&dir);
    let prompt = dir.join("system-prompt.md");
    std::fs::write(&prompt, "host instructions").unwrap();
    let extension = dir.join("gentle.ts");
    std::fs::write(&extension, "// extension").unwrap();

    // SAFETY: nothing else runs in this test binary at this point.
    unsafe {
        std::env::set_var("GENTLE_SHELL_BIN", &bridge);
        std::env::set_var("GSG_AGENT_KIND", "claude");
    }
    pi_rpc::set_system_prompt(Some(prompt.clone()));
    pi_rpc::set_extensions(vec![extension]);
    pi_rpc::forget_cached();

    // What the claude profile builds: its binary, the RPC flag, no Pi's own.
    let spec = pi_rpc::resolve_backend(&dir).expect("the bridge resolves as the launcher");
    assert_eq!(spec.program, bridge, "the profile's binary is what runs");
    assert_eq!(
        spec.args,
        ["--mode".to_string(), "rpc".to_string()],
        "the RPC launch, without --append-system-prompt or --extension"
    );
    assert!(
        spec.bundled.is_none(),
        "a plain bridge is no bundled install"
    );

    // Bounded: the fake bridge must answer within a few seconds, and a
    // broken one fails the test instead of hanging it.
    let (process, rx) = PiProcess::spawn(&spec).expect("the bridge starts");
    let (tx, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let first = pollster::block_on(rx.recv())
            .map(|first| format!("{first:?}"))
            .ok();
        let response = pollster::block_on(process.request(json!({"type": "get_state"})))
            .map(|response| response.data.to_string())
            .ok();
        let _ = tx.send((first, response));
        process.shutdown(Duration::from_secs(5));
    });
    let (first, response) = done
        .recv_timeout(Duration::from_secs(20))
        .expect("the bridge answers within 20 s");
    assert!(
        first
            .as_deref()
            .is_some_and(|first| first.contains("agent_start")),
        "first record: {first:?}"
    );
    assert_eq!(
        response.as_deref(),
        Some("{\"model\":null}"),
        "get_state answered: {response:?}"
    );

    let log = log(&dir);
    assert!(
        log.starts_with("--mode rpc\n"),
        "the bridge got the RPC args and nothing else: {log}"
    );
    assert!(log.contains("\"type\":\"get_state\""), "{log}");

    // The same launch for a Pi profile keeps the host's system prompt: the
    // hook only fires when the profile asks for it.
    // SAFETY: as above.
    unsafe { std::env::remove_var("GSG_AGENT_KIND") };
    pi_rpc::forget_cached();
    let pi = pi_rpc::resolve_backend(&dir).expect("the launcher resolves");
    assert_eq!(
        pi.args,
        [
            "--mode".to_string(),
            "rpc".to_string(),
            "--append-system-prompt".to_string(),
            prompt.to_string_lossy().into_owned(),
            "--extension".to_string(),
            dir.join("gentle.ts").to_string_lossy().into_owned()
        ]
    );

    // SAFETY: as above.
    unsafe { std::env::remove_var("GENTLE_SHELL_BIN") };
    pi_rpc::set_system_prompt(None);
    pi_rpc::forget_cached();
    let _ = std::fs::remove_dir_all(&dir);
}
