//! The launch arguments the app passes an agent, and the environment this
//! bridge reads.

use std::path::PathBuf;

/// What the app asked for at launch.
#[derive(Debug, Default, Clone)]
pub struct Options {
    /// Model the tab started with (`--model`), if any.
    pub model: Option<String>,
    /// Folder to run Claude Code in (`--folder`/first positional), if any.
    pub cwd: Option<PathBuf>,
    /// Print the version and exit: the app probes every launcher that way.
    pub version: bool,
    /// The pane a follow tab shows (`--follow-pane`): the transcript comes
    /// from the pane host, never from a Claude Code process of our own.
    pub follow_pane: Option<u64>,
    /// Which pane host speaks (`--host`): `zterm` when absent.
    pub host: Option<String>,
    /// The host's session (`--host-session`).
    pub host_session: Option<String>,
    /// What the followed pane runs (`--follow-format`): `claude` (the
    /// default) or `pi`, whose session file is Pi's own messages.
    pub follow_format: Option<String>,
    /// The thinking level the tab starts with (`--thinking`: `off`…`max`),
    /// sent as Claude Code's `--effort`; an unknown one is ignored.
    pub thinking: Option<String>,
}

/// Flags whose value always follows them, so the value is not read as a folder.
const VALUE_FLAGS: [&str; 17] = [
    "--follow-format",
    "--model",
    "--provider",
    "--mode",
    "--append-system-prompt",
    "--extension",
    "--session",
    "--session-dir",
    "--follow-pane",
    "--host",
    "--host-session",
    "--name",
    "--thinking",
    "--permission-mode",
    "--api-key",
    "--base-url",
    "--system-prompt",
];

/// Parse the app's launch arguments. Everything this backend cannot honour is
/// accepted and ignored: the tab must start, not fail on a flag.
pub fn parse(args: impl IntoIterator<Item = String>) -> Options {
    let mut options = Options::default();
    let mut args = args.into_iter();
    let mut wants_value = false;
    while let Some(arg) = args.next() {
        if wants_value {
            wants_value = false;
            continue;
        }
        match arg.as_str() {
            "--version" | "-v" | "--help" | "-h" => options.version = true,
            "--model" => options.model = args.next().filter(|value| !value.is_empty()),
            "--follow-pane" => options.follow_pane = args.next().and_then(|pane| pane.parse().ok()),
            "--thinking" => {
                options.thinking = args
                    .next()
                    .filter(|level| crate::models::THINKING_LEVELS.contains(&level.as_str()))
            }
            "--follow-format" => {
                options.follow_format = args.next().filter(|value| !value.is_empty())
            }
            "--host" => options.host = args.next().filter(|value| !value.is_empty()),
            "--host-session" => {
                options.host_session = args.next().filter(|value| !value.is_empty())
            }
            folder if folder.starts_with('-') => wants_value = VALUE_FLAGS.contains(&folder),
            folder => {
                if options.cwd.is_none() {
                    options.cwd = Some(PathBuf::from(folder));
                }
            }
        }
    }
    options
}

/// The model to start Claude Code with.
pub fn model(options: &Options) -> String {
    options
        .model
        .clone()
        .or_else(|| std::env::var("GSG_CLAUDE_MODEL").ok())
        .filter(|model| !model.is_empty())
        .unwrap_or_else(crate::models::default_model)
}

/// The `--model` inside `GSG_CLAUDE_ARGS`, which Claude Code applies after the
/// ones this bridge passes, so it is the model that really runs.
pub fn model_in(extra: &[String]) -> Option<String> {
    extra
        .iter()
        .position(|arg| arg == "--model")
        .and_then(|index| extra.get(index + 1))
        .filter(|model| !model.is_empty())
        .cloned()
}

/// Claude Code's permission mode: `GSG_CLAUDE_PERMISSION_MODE` when it is
/// set, else the one the app last chose to keep, else `bypassPermissions`.
pub fn permission_mode() -> String {
    std::env::var("GSG_CLAUDE_PERMISSION_MODE")
        .ok()
        .filter(|mode| !mode.is_empty())
        .or_else(crate::resume::saved_mode)
        .unwrap_or_else(|| "bypassPermissions".to_string())
}

/// Extra arguments for every `claude` launch (`GSG_CLAUDE_ARGS`), split on
/// whitespace so `--model claude-haiku-5-5` works as written.
pub fn extra_args() -> Vec<String> {
    std::env::var("GSG_CLAUDE_ARGS")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// The `claude` program to run (`GSG_CLAUDE_BIN`).
pub fn program() -> String {
    std::env::var("GSG_CLAUDE_BIN")
        .ok()
        .filter(|bin| !bin.is_empty())
        .unwrap_or_else(|| "claude".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_the_app_sends_are_accepted_and_the_model_is_kept() {
        let options = parse(
            [
                "--mode",
                "rpc",
                "--no-session",
                "--model",
                "claude-haiku-5-5",
                "/tmp/folder",
            ]
            .map(str::to_string),
        );
        assert_eq!(options.model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(
            options.cwd.as_deref(),
            Some(std::path::Path::new("/tmp/folder"))
        );
        assert!(!options.version);
    }

    #[test]
    fn the_starting_effort_is_read_and_an_unknown_one_dropped() {
        let options = parse(["--thinking", "medium", "/tmp/f"].map(str::to_string));
        assert_eq!(options.thinking.as_deref(), Some("medium"));
        assert_eq!(options.cwd.as_deref(), Some(std::path::Path::new("/tmp/f")));
        let options = parse(["--thinking", "huge", "/tmp/f"].map(str::to_string));
        assert_eq!(options.thinking, None);
        assert_eq!(options.cwd.as_deref(), Some(std::path::Path::new("/tmp/f")));
    }

    #[test]
    fn a_probed_version_and_an_unknown_flag_do_not_break_launch() {
        assert!(parse(["--version".to_string()]).version);
        let options = parse(["--something-new".to_string(), "--mode".into(), "rpc".into()]);
        assert_eq!(options.cwd, None);
        assert_eq!(model(&options), crate::models::default_model());
    }

    #[test]
    fn a_follow_tab_names_its_pane_and_its_host() {
        let options = parse(
            [
                "--mode",
                "rpc",
                "--host",
                "zterm",
                "--host-session",
                "work",
                "--follow-pane",
                "7",
            ]
            .map(str::to_string),
        );
        assert_eq!(options.follow_pane, Some(7));
        assert_eq!(options.host.as_deref(), Some("zterm"));
        assert_eq!(options.host_session.as_deref(), Some("work"));
        // Their values are never read as the folder.
        assert_eq!(options.cwd, None);
    }
}
