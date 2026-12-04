//! zanagsu: Gentle Tower floors for the sessions this bridge runs.
//!
//! Gentle Pi publishes one JSON per live session in the tower hub
//! (`lib/tower-hub.ts`: `$GENTLE_TOWER_HOME`, or
//! `~/.gentle-shell/tower/sessions`), in the shape `lib/tower-snapshot.ts`
//! validates. The bridge writes the same file for its Claude Code session,
//! with its own pid (the Tower shows only live ones), and removes it when it
//! goes. The floor is not `basic`: that would hide its tasks and cost; the
//! actions the Tower may ask for (Talk, permission) are not read here.

use std::collections::HashSet;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const MAX_BYTES: usize = 64 * 1024;
const TODOS_MAX: usize = 200;
const SUBAGENTS_MAX: usize = 40;

/// The hub folder, as `towerHubDir` resolves it.
pub fn hub_dir() -> PathBuf {
    match std::env::var_os("GENTLE_TOWER_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".gentle-shell/tower/sessions"),
    }
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let mut cut: String = text.chars().take(max - 1).collect();
        cut.push('…');
        cut
    } else {
        text.to_string()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Todo {
    pub id: u64,
    pub title: String,
    pub status: &'static str,
}

/// What a floor shows, gathered from Claude Code's records and the bridge.
pub struct Tower {
    dir: PathBuf,
    pub session_id: Option<String>,
    pub cwd: Option<PathBuf>,
    pub name: Option<String>,
    pub model: String,
    pub effort: Option<String>,
    pub window: u64,
    /// Tokens the last assistant message put through the window.
    pub context_used: u64,
    pub cost: f64,
    pub input: u64,
    pub output: u64,
    pub todos: Vec<Todo>,
    /// Desktop's agent values (`Desktop::subagents()["agents"]`).
    pub subagents: Vec<Value>,
    counted: HashSet<String>,
    /// The file as last written (without `updatedAt`), and where.
    written: Option<(PathBuf, String)>,
}

impl Tower {
    pub fn new(dir: PathBuf) -> Self {
        Tower {
            dir,
            session_id: None,
            cwd: None,
            name: None,
            model: String::new(),
            effort: None,
            window: 0,
            context_used: 0,
            cost: 0.0,
            input: 0,
            output: 0,
            todos: Vec::new(),
            subagents: Vec::new(),
            counted: HashSet::new(),
            written: None,
        }
    }

    /// One Claude Code record (stream-json or transcript line).
    pub fn observe(&mut self, record: &Value) {
        if let Some(id) = record["session_id"]
            .as_str()
            .or_else(|| record["sessionId"].as_str())
        {
            self.session_id = Some(id.to_string());
        }
        if self.cwd.is_none()
            && let Some(cwd) = record["cwd"].as_str()
        {
            self.cwd = Some(PathBuf::from(cwd));
        }
        if record["type"] == "result"
            && let Some(cost) = record["total_cost_usd"].as_f64()
        {
            self.cost = cost;
        }
        if record["type"] != "assistant" {
            return;
        }
        let message = &record["message"];
        let usage = &message["usage"];
        if usage.is_object() {
            let used = [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ]
            .iter()
            .map(|k| usage[*k].as_u64().unwrap_or(0))
            .sum::<u64>();
            if used > 0 {
                self.context_used = used;
            }
            // One record per content block, each with the message's usage.
            let id = message["id"].as_str().unwrap_or_default().to_string();
            if id.is_empty() || self.counted.insert(id) {
                self.input += usage["input_tokens"].as_u64().unwrap_or(0);
                self.output += usage["output_tokens"].as_u64().unwrap_or(0);
            }
        }
        for block in message["content"].as_array().into_iter().flatten() {
            if block["type"] == "tool_use" {
                self.tool(block["name"].as_str().unwrap_or_default(), &block["input"]);
            }
        }
    }

    fn tool(&mut self, name: &str, input: &Value) {
        let status = |s: &str| match s {
            "completed" => "done",
            "in_progress" => "in_progress",
            _ => "pending",
        };
        match name {
            "TodoWrite" => {
                self.todos = input["todos"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, t)| Todo {
                        id: i as u64 + 1,
                        title: t["content"].as_str().unwrap_or_default().to_string(),
                        status: status(t["status"].as_str().unwrap_or_default()),
                    })
                    .collect();
            }
            "TaskCreate" => {
                let id = self.todos.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                let title = input["subject"]
                    .as_str()
                    .or_else(|| input["description"].as_str())
                    .unwrap_or_default();
                self.todos.push(Todo {
                    id,
                    title: title.to_string(),
                    status: "pending",
                });
            }
            "TaskUpdate" => {
                let id = input["taskId"]
                    .as_str()
                    .and_then(|v| v.parse().ok())
                    .or_else(|| input["taskId"].as_u64());
                let Some(id) = id else { return };
                if input["status"] == "deleted" {
                    self.todos.retain(|t| t.id != id);
                    return;
                }
                if let Some(todo) = self.todos.iter_mut().find(|t| t.id == id) {
                    if let Some(s) = input["status"].as_str() {
                        todo.status = status(s);
                    }
                    if let Some(subject) = input["subject"].as_str() {
                        todo.title = subject.to_string();
                    }
                }
            }
            _ => {}
        }
    }

    /// The id the file is named by: Claude Code's session, or the bridge's
    /// pid until Claude Code says it.
    fn id(&self) -> String {
        self.session_id
            .clone()
            .filter(|id| safe_id(id))
            .unwrap_or_else(|| format!("claude-direct-{}", std::process::id()))
    }

    /// The snapshot as `tower-snapshot.ts` reads it.
    pub fn snapshot(&self, now: u64) -> Value {
        let cwd = self
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let cwd = cwd.to_string_lossy().to_string();
        let project = clip(cwd.rsplit('/').find(|p| !p.is_empty()).unwrap_or(&cwd), 200);
        let name = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| clip(n, 200))
            .unwrap_or_else(|| project.clone());
        let percent = (self.window > 0)
            .then(|| (self.context_used as f64 * 100.0 / self.window as f64).min(100.0));
        let todos: Vec<Value> = self
            .todos
            .iter()
            .take(TODOS_MAX)
            .map(|t| json!({"id": t.id, "title": clip(&t.title, 300), "status": t.status}))
            .collect();
        let subagents = subagents(&self.subagents);
        let model = if self.model.is_empty() {
            "no-model"
        } else {
            &self.model
        };
        let mut snapshot = json!({
            "pid": std::process::id(),
            "version": 1,
            "sessionId": self.id(),
            "name": name,
            "project": {"cwd": cwd, "name": project},
            "model": clip(model, 160),
            "context": {"percent": percent, "window": self.window},
            "cost": {"total": self.cost, "input": self.input, "output": self.output},
            "todos": todos,
            "subagents": subagents,
            "updatedAt": now,
        });
        if let Some(effort) = &self.effort {
            snapshot["effort"] = json!(clip(effort, 80));
        }
        let omitted_todos = self.todos.len().saturating_sub(TODOS_MAX);
        let omitted_agents = self.subagents.len().saturating_sub(SUBAGENTS_MAX);
        if omitted_todos + omitted_agents > 0 {
            let mut omitted = json!({});
            if omitted_todos > 0 {
                omitted["todos"] = json!(omitted_todos);
            }
            if omitted_agents > 0 {
                omitted["subagents"] = json!(omitted_agents);
            }
            snapshot["omitted"] = omitted;
        }
        snapshot
    }

    /// Write the floor when it changed; errors are the Tower's loss, not the
    /// session's, so they are dropped.
    pub fn publish(&mut self) {
        let mut snapshot = self.snapshot(0);
        let body = snapshot.to_string();
        let target = self.dir.join(format!("{}.json", self.id()));
        if self.written.as_ref() == Some(&(target.clone(), body)) {
            return;
        }
        snapshot["updatedAt"] = json!(now_ms());
        let text = snapshot.to_string();
        if text.len() > MAX_BYTES || write_atomic(&self.dir, &target, &text).is_err() {
            return;
        }
        // The session id arrived: the pid-named file goes.
        if let Some((old, _)) = &self.written
            && *old != target
        {
            let _ = std::fs::remove_file(old);
        }
        snapshot["updatedAt"] = json!(0);
        self.written = Some((target, snapshot.to_string()));
    }

    pub fn remove(&mut self) {
        if let Some((path, _)) = self.written.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for Tower {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Desktop's agents as tower helpers: role without the package prefix, and
/// a word from the id when the role repeats.
fn subagents(agents: &[Value]) -> Vec<Value> {
    let role = |a: &Value| {
        let raw = a["agent"].as_str().unwrap_or_default();
        let role: String = raw
            .trim_start_matches("gentle-ai-")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<String>()
            .to_lowercase();
        if role.is_empty() {
            "helper".to_string()
        } else {
            clip(&role, 80)
        }
    };
    let roles: Vec<String> = agents.iter().take(SUBAGENTS_MAX).map(role).collect();
    agents
        .iter()
        .take(SUBAGENTS_MAX)
        .zip(&roles)
        .map(|(a, role)| {
            let id = a["id"].as_str().unwrap_or_default();
            let name = if roles.iter().filter(|r| *r == role).count() > 1 {
                let word: String = id
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_lowercase();
                let tail = &word[word.len().saturating_sub(4)..];
                clip(
                    &format!("{role}-{}", if tail.is_empty() { "x" } else { tail }),
                    80,
                )
            } else {
                role.clone()
            };
            let mut helper = json!({
                "id": id,
                "role": role,
                "name": name,
                "status": clip(a["status"].as_str().unwrap_or("unknown"), 80),
                "cost": a["usage"]["cost"].as_f64().unwrap_or(0.0),
                "tokens": a["usage"]["total"].as_u64().unwrap_or(0),
            });
            if let Some(step) = a["lastStep"].as_str().filter(|s| !s.is_empty()) {
                helper["lastStep"] = json!(clip(step, 300));
            }
            helper
        })
        .collect()
}

/// tmp + rename, folder 0700 and file 0600, as `writeTowerSnapshot` does.
fn write_atomic(dir: &Path, target: &Path, body: &str) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other("tower hub is not a directory"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("x");
    let temp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), now_ms()));
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .and_then(|mut file| file.write_all(body.as_bytes()))
        .and_then(|()| std::fs::rename(&temp, target));
    let _ = std::fs::remove_file(&temp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_becomes_a_floor_the_tower_validates() {
        let dir = std::env::temp_dir().join(format!("tower-test-{}", std::process::id()));
        let mut tower = Tower::new(dir.clone());
        tower.model = "claude-opus-5-5".into();
        tower.effort = Some("medium".into());
        tower.window = 200_000;
        tower.observe(&json!({"type": "system", "subtype": "init", "session_id": "abc-123", "cwd": "/home/x/proyecto"}));
        tower.observe(&json!({"type": "assistant", "message": {"id": "m1",
            "usage": {"input_tokens": 1000, "cache_read_input_tokens": 49000, "output_tokens": 20},
            "content": [{"type": "tool_use", "name": "TodoWrite", "input": {"todos": [
                {"content": "leer", "status": "completed"},
                {"content": "escribir", "status": "in_progress"}]}}]}}));
        tower.observe(&json!({"type": "assistant", "message": {"id": "m2",
            "content": [{"type": "tool_use", "name": "TaskCreate", "input": {"subject": "probar"}},
                        {"type": "tool_use", "name": "TaskUpdate", "input": {"taskId": "1", "status": "deleted"}}]}}));
        tower.observe(&json!({"type": "result", "total_cost_usd": 0.25}));
        tower.subagents = vec![json!({"id": "a1", "agent": "Explore", "status": "running",
            "lastStep": "running", "usage": {"total": 10, "cost": 0.0}})];
        let s = tower.snapshot(5);
        // isTowerSnapshot's checks, then the fields a floor draws.
        assert_eq!(s["version"], 1);
        assert_eq!(s["sessionId"], "abc-123");
        assert_eq!(s["name"], "proyecto");
        assert!(s["todos"].is_array() && s["subagents"].is_array());
        assert_eq!(
            s["project"],
            json!({"cwd": "/home/x/proyecto", "name": "proyecto"})
        );
        assert_eq!(s["model"], "claude-opus-5-5");
        assert_eq!(s["effort"], "medium");
        assert_eq!(s["context"], json!({"percent": 25.0, "window": 200_000}));
        assert_eq!(
            s["cost"],
            json!({"total": 0.25, "input": 1000, "output": 20})
        );
        let todos: Vec<(u64, &str, &str)> = s["todos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["id"].as_u64().unwrap(),
                    t["title"].as_str().unwrap(),
                    t["status"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            todos,
            vec![(2, "escribir", "in_progress"), (3, "probar", "pending")]
        );
        assert_eq!(s["subagents"][0]["role"], "explore");
        assert_eq!(s["subagents"][0]["status"], "running");
        assert_eq!(s["pid"], std::process::id());
        assert!(s.get("basic").is_none());

        tower.publish();
        let file = dir.join("abc-123.json");
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(written["sessionId"], "abc-123");
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(tower);
        assert!(!file.exists(), "the floor goes with the bridge");
        let _ = std::fs::remove_dir_all(dir);
    }
}
