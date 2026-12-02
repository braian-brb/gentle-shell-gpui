//! Replays real Claude Code transcripts through the follow path (`Stream`)
//! into the app's own transcript model, and counts what would show twice:
//! "Working…" indicators at once, tool cards and prompts.

use super::*;
use gentle_core::transcript::{Block, Item, ToolStatus, Transcript};

/// One line per item, to compare the live chat with the reopened one.
fn kinds(t: &Transcript) -> Vec<String> {
    t.items
        .iter()
        .map(|item| match item {
            Item::Assistant { blocks, .. } => format!(
                "assistant {}",
                blocks
                    .iter()
                    .map(|b| match b {
                        Block::Text(_) => "text",
                        Block::Thinking(t) if t.is_empty() => "thinking0",
                        Block::Thinking(_) => "thinking",
                        Block::ToolCall => "call",
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Item::Tool { name, .. } => format!("tool {name}"),
            Item::User { text, .. } => {
                format!("user {}", text.chars().take(30).collect::<String>())
            }
            Item::Notice { text, .. } => {
                format!("notice {}", text.chars().take(30).collect::<String>())
            }
            other => format!("{:?}", std::mem::discriminant(other)),
        })
        .collect()
}

/// The "Working…"/thinking rows the chat would draw right now (view.rs:
/// a streaming assistant item without a live thought, and the tail pulse).
fn indicators(t: &Transcript) -> usize {
    let mut n = 0;
    for item in &t.items {
        // Its live thought or its "Working…": one row either way.
        if let Item::Assistant {
            streaming: true, ..
        } = item
        {
            n += 1;
        }
    }
    if t.running {
        let idle_tail = match t.items.last() {
            Some(Item::Assistant { streaming, .. }) => !streaming,
            Some(Item::Tool { status, .. }) => *status != ToolStatus::Running,
            Some(Item::Shell { running, .. }) => !running,
            _ => true,
        };
        n += usize::from(idle_tail);
    }
    n
}

/// Feed records as `Follow::record` does, `split` of them as the opening
/// history (`get_messages`) and the rest live.
fn replay(records: &[Value], history: &[Value]) -> (Transcript, usize, usize) {
    let mut t = Transcript::default();
    t.load_messages(history);
    let mut stream = Stream::default();
    let mut busy = false;
    let (mut worst, mut doubled) = (0, 0);
    let mut apply = |t: &mut Transcript, events: Vec<Value>| {
        for event in events {
            t.apply(&event);
            let n = indicators(t);
            worst = worst.max(n);
            doubled += usize::from(n > 1);
        }
    };
    for record in records {
        if is_interrupt(record) {
            let mut events = stream.feed(record);
            events.extend(stream.close());
            if busy {
                busy = false;
                events.push(json!({"type": "agent_settled", "aborted": true}));
            }
            apply(&mut t, events);
            continue;
        }
        if !busy && is_typed_prompt(record) {
            busy = true;
            apply(&mut t, vec![json!({"type": "agent_start"})]);
        }
        if record["type"] == "queue-operation" {
            continue;
        }
        if record["type"] == "system"
            && matches!(
                record["subtype"].as_str(),
                Some("turn_duration" | "stop_hook_summary")
            )
        {
            let mut events = stream.close();
            if busy {
                busy = false;
                events.push(json!({"type": "agent_settled", "aborted": false}));
            }
            apply(&mut t, events);
            continue;
        }
        let events = stream.feed(record);
        apply(&mut t, events);
    }
    (t, worst, doubled)
}

fn duplicates(t: &Transcript) -> (usize, usize) {
    let mut calls = HashSet::new();
    let mut tools = 0;
    let mut users = 0;
    let mut last_user: Option<&str> = None;
    for item in &t.items {
        match item {
            Item::Tool { call_id, .. } => tools += usize::from(!calls.insert(call_id.clone())),
            Item::User { text, .. } => {
                users += usize::from(last_user == Some(text.as_str()));
                last_user = Some(text);
            }
            Item::Assistant { .. } => last_user = None,
            _ => {}
        }
    }
    (tools, users)
}

/// `REPLAY=<file.jsonl>[:<file.jsonl>…] cargo test -p claude-direct replay -- --ignored --nocapture`
#[test]
#[ignore]
fn replay_real_transcripts() {
    let files = std::env::var("REPLAY").unwrap_or_default();
    // tool name -> (cards, finished without output, still running, failed)
    let mut stats: std::collections::BTreeMap<String, [usize; 4]> = Default::default();
    for file in files.split(':').filter(|f| !f.is_empty()) {
        let path = Path::new(file);
        let records = records_of(path);
        let (live, worst, doubled) = replay(&records, &[]);
        let (tools, users) = duplicates(&live);
        let full = resume::load_file(path);
        let mut whole = Transcript::default();
        whole.load_messages(&full);
        let (htools, husers) = duplicates(&whole);
        for item in &live.items {
            if let Item::Tool {
                name,
                status,
                output,
                images,
                details,
                ..
            } = item
            {
                let row = stats.entry(name.clone()).or_default();
                row[0] += 1;
                let edited = details["diff"].as_str().is_some();
                row[1] += usize::from(
                    *status != ToolStatus::Running
                        && output.trim().is_empty()
                        && images.is_empty()
                        && !edited,
                );
                row[2] += usize::from(*status == ToolStatus::Running);
                row[3] += usize::from(*status == ToolStatus::Failed);
            }
        }
        if let Ok(dir) = std::env::var("REPLAY_DUMP") {
            let name = path.file_stem().unwrap().to_string_lossy().to_string();
            let _ = std::fs::write(format!("{dir}/{name}.live"), kinds(&live).join("\n"));
            let _ = std::fs::write(format!("{dir}/{name}.history"), kinds(&whole).join("\n"));
        }
        println!(
            "{file}: records {} live items {} (history {}), max indicators {worst}, steps with >1 {doubled}, dup tools {tools}/{htools}, dup prompts {users}/{husers}",
            records.len(),
            live.items.len(),
            whole.items.len(),
        );
    }
    println!("TOOLS name: cards / no-output / still-running / failed");
    for (name, [cards, empty, running, failed]) in &stats {
        println!("TOOLS {name}: {cards} / {empty} / {running} / {failed}");
    }
}

/// A tool turn as Claude Code writes it (thought, two parallel calls, their
/// results, the answer) never shows two "Working…" rows at once.
#[test]
fn a_tool_turn_shows_one_working_row() {
    let records = [
        json!({"type": "user", "message": {"role": "user", "content": "mirá"}}),
        json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": ""}]}}),
        json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}]}}),
        json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t2", "name": "Read", "input": {"file_path": "a"}}]}}),
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "a"}]}}),
        json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t2", "content": "b"}]}}),
        json!({"type": "assistant", "message": {"id": "m2", "content": [{"type": "thinking", "thinking": "listo"}]}}),
        json!({"type": "assistant", "message": {"id": "m2", "content": [{"type": "text", "text": "Hecho."}]}}),
        json!({"type": "system", "subtype": "turn_duration", "durationMs": 10}),
    ];
    let (t, worst, _) = replay(&records, &[]);
    assert_eq!(worst, 1);
    assert_eq!(duplicates(&t), (0, 0));
    let tools = t
        .items
        .iter()
        .filter(|i| matches!(i, Item::Tool { .. }))
        .count();
    assert_eq!(tools, 2);
    assert!(t.items.iter().all(|i| !matches!(
        i,
        Item::Assistant {
            streaming: true,
            ..
        }
    )));
    let (_, worst, _) = replay(&records_of(&super::tests::fixture()), &[]);
    assert!(worst <= 1, "{worst}");
}
