//! zanagsu: the next prompt a followed pane's person will likely write, for
//! the composer's grey suggestion (Tab takes it). A pane's Claude Code is
//! interactive, so `--prompt-suggestions` never reaches this bridge: one small
//! `claude -p` on haiku guesses it from the last prompt and answer instead.
//! No hooks, tools, MCP or saved session: it costs ~2k tokens and ~2 s.

use std::process::{Command, Stdio};

const SYSTEM: &str = "Predecís el próximo mensaje que la persona le va a escribir a su \
asistente de código. Respondé SOLO ese mensaje: corto (máx. 12 palabras), en el idioma y \
tono de la persona, sin comillas ni explicación. Si no hay un próximo paso obvio, respondé vacío.";

/// The guess for this exchange, `None` when there is none or the call failed.
pub fn guess(prompt: &str, answer: &str) -> Option<String> {
    let input = format!(
        "Persona: {}\n\nAsistente: {}",
        tail(prompt, 2000),
        tail(answer, 3000)
    );
    let output = Command::new(crate::args::program())
        .args([
            "-p",
            "--model",
            "haiku",
            "--setting-sources",
            "",
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--system-prompt",
            SYSTEM,
            &input,
        ])
        // Away from any project, so no CLAUDE.md joins the call.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let text = text.trim().trim_matches(['"', '«', '»', '“', '”']).trim();
    (!text.is_empty() && !text.contains('\n') && text.chars().count() <= 200)
        .then(|| text.to_string())
}

/// The last `max` characters of `text`: the end of a long answer is what
/// asks for the next step.
fn tail(text: &str, max: usize) -> &str {
    let count = text.chars().count();
    if count <= max {
        return text;
    }
    let skip = text.char_indices().nth(count - max).map_or(0, |(at, _)| at);
    &text[skip..]
}
