//! zanagsu: app profiles, a layer patched over upstream (see ZANAGSU.md).
//!
//! A profile picks the app's data folder, the agent's command, the tab a new
//! workspace starts with and extra environment. Three are built in: `raw`
//! (upstream as is), `zanagsu` (the default) and `claude` (Claude Code
//! straight through a `gsg-claude-direct` RPC bridge, `agent_kind: claude`).
//! `app-profiles.json` in the
//! app's config folder overrides or adds profiles. Not to be confused with
//! `features::profiles` (Gentle Shell's model routing profiles).
//!
//! The data folder belongs to the whole process, so the profile is chosen
//! once at launch ([`apply`]) and switching relaunches the app ([`switch`]).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use gpui_kit::{App, KeyBinding, actions};
use serde::Deserialize;

actions!(gentle, [NewClaudeTab]);

/// ⌥⌘C / Ctrl+Alt+C: a Claude Code tab.
pub fn bind_keys(cx: &mut App) {
    let key = if cfg!(target_os = "macos") {
        "cmd-alt-c"
    } else {
        "ctrl-alt-c"
    };
    cx.bind_keys([KeyBinding::new(key, NewClaudeTab, None)]);
}

pub const RAW: &str = "raw";
pub const ZANAGSU: &str = "zanagsu";
/// Claude Code directly: the app talks to its RPC bridge, not to Pi.
pub const CLAUDE: &str = "claude";
/// The bridge the `claude` profile runs (`crates/claude-direct`).
pub const CLAUDE_AGENT: &str = "gsg-claude-direct";
/// The flag that picks a profile for one launch.
pub const FLAG: &str = "--profile";
/// The variable that picks a profile; set to the active one for children.
pub const ENV: &str = "GSG_PROFILE";
/// Upstream's agent command; any other one goes in `GENTLE_SHELL_BIN`.
const UPSTREAM_AGENT: &str = "gentle-shell";
const DATA_DIR_ENV: &str = "GENTLE_SHELL_GPUI_DATA_DIR";
const AGENT_BIN_ENV: &str = "GENTLE_SHELL_BIN";
/// `pi` or `claude`, for the crates below the app that must skip Pi-only
/// things (pi-rpc's launch args): they don't depend on this module.
pub const KIND_ENV: &str = "GSG_AGENT_KIND";
/// The keys the active profile set, so a child app can tell them apart
/// from the user's own.
const SET_ENV: &str = "GSG_PROFILE_SET";

/// This build carries the zanagsu patches: upstream's self-update would
/// replace it with the official release, so it only points at
/// `zanagsu/update.sh`.
pub const PATCHED_BUILD: bool = true;

pub fn update_hint(version: &impl std::fmt::Display) -> String {
    format!(
        "Gentle Shell {version} is out. This is the zanagsu build: update it with zanagsu/update.sh."
    )
}

/// The tab a new workspace (or one whose last tab closed) starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartupTab {
    #[default]
    Agent,
    Terminal,
    Claude,
}

/// How the window frames its content: upstream's rounded cards with gaps
/// between them, or flat, edge to edge like zterm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Frame {
    #[default]
    Cards,
    Flat,
}

/// Which agent a profile runs. `Claude` is not Pi: it skips everything only
/// Pi understands (its launcher `--version`, its system prompt and extension
/// flags, its setup and provider checks, its session files).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    #[default]
    Pi,
    Claude,
}

impl AgentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentKind::Pi => "pi",
            AgentKind::Claude => "claude",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppProfile {
    pub name: String,
    /// `None`: upstream's data folder.
    pub data_dir: Option<PathBuf>,
    pub agent_command: String,
    pub agent_kind: AgentKind,
    pub startup_tab: StartupTab,
    pub frame: Frame,
    pub env: BTreeMap<String, String>,
    /// zanagsu: the terminal that hosts the panes whose sidebar the app shows
    /// (patch 14), if any.
    pub pane_host: Option<PaneHostConfig>,
    /// zanagsu: share the composer's draft with the input box of the Claude
    /// Code pane a tab follows, in both directions (patch 14). Off unless a
    /// profile asks for it: it types into that pane.
    pub share_draft: bool,
    /// zanagsu: the agent Alt+A opens when it opens a new one
    /// (`alt_a_agent`, `alt_a_model`, `alt_a_effort`).
    pub alt_a: AltA,
}

/// zanagsu: what a new agent opened with Alt+A runs. `agent` is `Claude`:
/// Claude Code through the `gsg-claude-direct` bridge, whatever the profile's
/// own agent is; `Pi`: the profile's agent, as any other new tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AltA {
    pub agent: AgentKind,
    /// The model it starts on; `None`: the bridge's default (the `default`
    /// of `claude-direct-models.toml`).
    pub model: Option<String>,
    /// The effort it starts with (a thinking level: `low`, `medium`,
    /// `high`…); `None`: the bridge's (`off`, Claude Code's own default).
    pub effort: Option<String>,
}

/// zanagsu: a pane's agent other than the profile's: Claude Code through the
/// bridge, on this model and effort.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltAgent {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl AltA {
    /// The agent a new Alt+A pane runs instead of the profile's, if any.
    pub fn agent(&self) -> Option<AltAgent> {
        (self.agent == AgentKind::Claude).then(|| AltAgent {
            model: self.model.clone(),
            effort: self.effort.clone(),
        })
    }
}

/// zanagsu: which pane host to speak to, and its session
/// (`pane_host: { kind: "zterm", session: "default" }`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneHostConfig {
    /// `zterm` today; see `pane_host::from_config`.
    pub kind: String,
    pub session: String,
}

/// `pane_host` as the file writes it: both fields optional.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PaneHostEntry {
    pub kind: Option<String>,
    pub session: Option<String>,
}

/// One profile as written in `app-profiles.json`: every field optional, laid
/// over the built-in profile of the same name.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProfileEntry {
    /// `""` means upstream's data folder.
    pub data_dir: Option<String>,
    pub agent_command: Option<String>,
    pub agent_kind: Option<AgentKind>,
    pub startup_tab: Option<StartupTab>,
    pub frame: Option<Frame>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// zanagsu: `pane_host`, e.g. `{ "kind": "zterm", "session": "default" }`;
    /// absent, no link.
    pub pane_host: Option<PaneHostEntry>,
    /// zanagsu: the old name of `pane_host` (a zterm session); still read, so
    /// an existing file keeps working.
    pub zterm_session: Option<String>,
    /// zanagsu: `share_draft`, off when absent.
    pub share_draft: Option<bool>,
    /// zanagsu: `alt_a_agent` (`pi` | `claude`), `alt_a_model` and
    /// `alt_a_effort`; an empty model or effort is the bridge's own default.
    pub alt_a_agent: Option<AgentKind>,
    pub alt_a_model: Option<String>,
    pub alt_a_effort: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProfilesFile {
    pub default: Option<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileEntry>,
}

/// `~` at the start of a path is the home folder.
fn expand(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// The built-in profile `name`, or a new one with its own data folder
/// (`<data>/gentle-shell-gpui-<name>`).
fn builtin(name: &str, data: Option<&Path>) -> AppProfile {
    let claude = name == CLAUDE;
    AppProfile {
        name: name.to_string(),
        data_dir: (name != RAW)
            .then(|| data.map(|d| d.join(format!("gentle-shell-gpui-{name}"))))
            .flatten(),
        agent_command: if claude {
            CLAUDE_AGENT.to_string()
        } else {
            UPSTREAM_AGENT.to_string()
        },
        agent_kind: if claude {
            AgentKind::Claude
        } else {
            AgentKind::Pi
        },
        startup_tab: match name {
            RAW | CLAUDE => StartupTab::Agent,
            _ => StartupTab::Terminal,
        },
        frame: if name == RAW {
            Frame::Cards
        } else {
            Frame::Flat
        },
        env: BTreeMap::new(),
        // zanagsu: zterm in its default session, as raw has no pane host.
        pane_host: (name != RAW).then(|| PaneHostConfig {
            kind: "zterm".to_string(),
            session: "default".to_string(),
        }),
        // The draft is shared with the pane a tab follows only when a profile
        // asks for it: it types into that pane.
        share_draft: false,
        // zanagsu: Alt+A in zanagsu opens Claude Code on Opus 5.5 at medium
        // effort; elsewhere the profile's own agent.
        alt_a: if name == ZANAGSU {
            AltA {
                agent: AgentKind::Claude,
                model: Some("claude-opus-5-5".to_string()),
                effort: Some("medium".to_string()),
            }
        } else {
            AltA::default()
        },
    }
}

/// The names to offer: the built-in ones, then the file's.
pub fn names(file: Option<&ProfilesFile>) -> Vec<String> {
    let mut names = vec![ZANAGSU.to_string(), CLAUDE.to_string(), RAW.to_string()];
    for name in file.into_iter().flat_map(|f| f.profiles.keys()) {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// The active profile: `--profile` > `GSG_PROFILE` > the file's `default` >
/// `zanagsu`. An unknown name falls through to the next choice.
pub fn resolve(
    cli: Option<&str>,
    env: Option<&str>,
    file: Option<&ProfilesFile>,
    home: Option<&Path>,
    data: Option<&Path>,
) -> AppProfile {
    let known = names(file);
    let name = [cli, env, file.and_then(|f| f.default.as_deref())]
        .into_iter()
        .flatten()
        .find(|name| known.iter().any(|k| k == name))
        .unwrap_or(ZANAGSU);
    let mut profile = builtin(name, data);
    if let Some(entry) = file.and_then(|f| f.profiles.get(name)) {
        if let Some(dir) = &entry.data_dir {
            profile.data_dir = (!dir.is_empty()).then(|| expand(dir, home));
        }
        if let Some(command) = entry.agent_command.as_ref().filter(|c| !c.is_empty()) {
            profile.agent_command = command.clone();
        }
        if let Some(kind) = entry.agent_kind {
            profile.agent_kind = kind;
        }
        if let Some(tab) = entry.startup_tab {
            profile.startup_tab = tab;
        }
        if let Some(frame) = entry.frame {
            profile.frame = frame;
        }
        // zanagsu: the pane host to show; the old `zterm_session` string still
        // names one, and an empty value turns the link off.
        if let Some(host) = &entry.pane_host {
            let kind = host
                .kind
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty());
            let session = host
                .session
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            profile.pane_host = Some(PaneHostConfig {
                kind: kind.unwrap_or("zterm").to_string(),
                session: session.unwrap_or("default").to_string(),
            });
        }
        if let Some(session) = entry.zterm_session.as_deref().map(str::trim) {
            profile.pane_host = (!session.is_empty()).then(|| PaneHostConfig {
                kind: "zterm".to_string(),
                session: session.to_string(),
            });
        }
        if let Some(share) = entry.share_draft {
            profile.share_draft = share;
        }
        if let Some(agent) = entry.alt_a_agent {
            profile.alt_a.agent = agent;
        }
        // An empty model or effort leaves it to the bridge.
        let set = |value: &Option<String>| value.as_deref().map(|v| v.trim().to_string());
        if let Some(model) = set(&entry.alt_a_model) {
            profile.alt_a.model = (!model.is_empty()).then_some(model);
        }
        if let Some(effort) = set(&entry.alt_a_effort) {
            profile.alt_a.effort = (!effort.is_empty()).then_some(effort);
        }
        profile.env = entry.env.clone();
    }
    profile
}

/// The value after `--profile` (or of `--profile=name`) in `args`.
pub fn flag_value(args: impl IntoIterator<Item = OsString>) -> Option<String> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy().into_owned();
        if arg == FLAG {
            return args.next().map(|v| v.to_string_lossy().into_owned());
        }
        if let Some(value) = arg.strip_prefix("--profile=") {
            return Some(value.to_string());
        }
    }
    None
}

pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("gentle-shell-gpui").join("app-profiles.json"))
}

/// The file, when present; a broken one is reported and ignored.
pub fn read_file() -> Option<ProfilesFile> {
    let path = config_path()?;
    let text = std::fs::read_to_string(&path).ok()?;
    match serde_json::from_str(&text) {
        Ok(file) => Some(file),
        Err(error) => {
            eprintln!("gentle-shell-gpui: ignoring {}: {error}", path.display());
            None
        }
    }
}

struct Active {
    profile: AppProfile,
    /// The variables [`apply`] changed, with their values before, so a
    /// relaunch into another profile starts from the user's environment.
    previous: Vec<(String, Option<OsString>)>,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

/// The active profile (`raw` before [`apply`] runs, as in tests).
pub fn active() -> AppProfile {
    ACTIVE
        .get()
        .map(|a| a.profile.clone())
        .unwrap_or_else(|| builtin(RAW, None))
}

/// The active profile frames the window flat (zterm-like), not in cards.
pub fn flat() -> bool {
    ACTIVE
        .get()
        .is_some_and(|active| active.profile.frame == Frame::Flat)
}

/// The names to offer in the switcher.
pub fn available() -> Vec<String> {
    names(read_file().as_ref())
}

/// The active profile's agent kind.
pub fn agent_kind() -> AgentKind {
    active().agent_kind
}

/// The active agent is Pi: its launcher `--version`, system prompt and
/// extension flags, setup checks and session files apply. A `claude` profile
/// says no and the app skips them (ZANAGSU.md).
pub fn pi_agent() -> bool {
    agent_kind() == AgentKind::Pi
}

/// A bare command name found on the PATH, else beside the running app (a
/// build drops the bridge next to it, `zanagsu/update.sh`), else beside the
/// dist binary when the daily desktop runs hot (the running exe is then
/// `target/hot-daily/live/hot-app-base`, and the base moves `GSG_HOT_DIST`
/// out of the environment into gentle-keep's `hot-dist`: read both); a path
/// is kept as is.
fn agent_bin(command: &str, home: Option<&Path>) -> PathBuf {
    let path = expand(command, home);
    if path.components().count() > 1 {
        return path;
    }
    let beside_app = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let beside_dist = gentle_keep::process::get::<PathBuf>("hot-dist")
        .or_else(|| std::env::var_os("GSG_HOT_DIST").map(PathBuf::from))
        .and_then(|dist| dist.parent().map(Path::to_path_buf));
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(beside_app)
        .chain(beside_dist)
        .map(|dir| dir.join(&path))
        .find(|candidate| candidate.is_file())
        .unwrap_or(path)
}

/// zanagsu: the Claude bridge, for a tab that follows a zterm pane though
/// the profile itself runs Pi (patch 14).
pub fn follow_bridge_bin() -> PathBuf {
    agent_bin(CLAUDE_AGENT, dirs::home_dir().as_deref())
}

/// zanagsu: `spec` launches Claude Code through its bridge on `agent`'s
/// model and effort, for one tab (Alt+A), whatever the profile's agent. In a
/// `claude` profile the bridge is already the program and stays.
pub fn direct_launch(spec: &mut pi_rpc::LaunchSpec, agent: &AltAgent) {
    if pi_agent() {
        spec.program = follow_bridge_bin();
        spec.launcher = spec.program.clone();
    }
    spec.args = direct_args(agent);
    spec.bundled = None;
}

/// The bridge's arguments for `agent`: its model (`--model`) and effort
/// (`--thinking`), each only when set.
fn direct_args(agent: &AltAgent) -> Vec<String> {
    let mut args = vec!["--mode".to_string(), "rpc".to_string()];
    for (flag, value) in [("--model", &agent.model), ("--thinking", &agent.effort)] {
        if let Some(value) = value {
            args.extend([flag.to_string(), value.clone()]);
        }
    }
    args
}

/// Choose the profile and set its environment. Runs first in `main`, before
/// any thread starts. An explicit `GENTLE_SHELL_GPUI_DATA_DIR` (isolated
/// testing, docs/development.md) wins over the profile's folder; one a
/// parent app's profile set (a launch from one of its terminals) doesn't.
pub fn apply() {
    // What an app profile up the process tree set is its, not the user's.
    for key in inherited_keys(std::env::var(SET_ENV).ok().as_deref()) {
        // SAFETY: called first thing in `main`, before any other thread.
        unsafe { std::env::remove_var(key) };
    }
    // SAFETY: as above.
    unsafe { std::env::remove_var(SET_ENV) };
    let file = read_file();
    let home = dirs::home_dir();
    let profile = resolve(
        flag_value(std::env::args_os().skip(1)).as_deref(),
        std::env::var(ENV).ok().as_deref(),
        file.as_ref(),
        home.as_deref(),
        dirs::data_dir().as_deref(),
    );
    let mut vars: Vec<(String, OsString)> = vec![
        (ENV.into(), profile.name.clone().into()),
        (KIND_ENV.into(), profile.agent_kind.as_str().into()),
    ];
    if let Some(dir) = &profile.data_dir
        && std::env::var_os(DATA_DIR_ENV).is_none_or(|d| d.is_empty())
    {
        vars.push((DATA_DIR_ENV.into(), dir.clone().into()));
    }
    if profile.agent_command != UPSTREAM_AGENT {
        let bin = agent_bin(&profile.agent_command, home.as_deref());
        vars.push((AGENT_BIN_ENV.into(), bin.into()));
    }
    for (key, value) in &profile.env {
        if valid_env(key, value) {
            vars.push((key.clone(), value.into()));
        } else {
            eprintln!(
                "gentle-shell-gpui: app profile {}: skipping the invalid variable {key:?}",
                profile.name
            );
        }
    }
    let previous = vars
        .iter()
        .map(|(key, _)| (key.clone(), std::env::var_os(key)))
        .collect();
    let set = vars
        .iter()
        .map(|(key, _)| key.as_str())
        .collect::<Vec<_>>()
        .join(",");
    for (key, value) in vars {
        // SAFETY: called first thing in `main`, before any other thread.
        unsafe { std::env::set_var(key, value) };
    }
    // SAFETY: as above.
    unsafe { std::env::set_var(SET_ENV, set) };
    let _ = ACTIVE.set(Active { profile, previous });
}

/// zanagsu: the hot mount's `apply`: the process already applied its
/// profile (target/dist's `main`, before it exec'd the base; or the dev
/// launch's own environment), so only this build's statics learn it. Never
/// touches the environment: GPUI's threads already run, and a dev launch's
/// `GENTLE_SHELL_GPUI_DATA_DIR` stays as given.
#[cfg(feature = "hot")]
pub fn adopt() {
    let file = read_file();
    let home = dirs::home_dir();
    let profile = resolve(
        flag_value(std::env::args_os().skip(1)).as_deref(),
        std::env::var(ENV).ok().as_deref(),
        file.as_ref(),
        home.as_deref(),
        dirs::data_dir().as_deref(),
    );
    // The daily desktop's `main` (target/dist) applied the profile: what it
    // set (GSG_PROFILE_SET) wasn't the user's, so a switch drops it. A dev
    // launch's environment is its own.
    let previous = if crate::app_exe() != std::env::current_exe().ok() {
        inherited_keys(std::env::var(SET_ENV).ok().as_deref())
            .into_iter()
            .map(|key| (key, None))
            .collect()
    } else {
        Vec::new()
    };
    let _ = ACTIVE.set(Active { profile, previous });
}

/// The keys a parent app's profile set, from its `GSG_PROFILE_SET`.
fn inherited_keys(set: Option<&str>) -> Vec<String> {
    set.unwrap_or_default()
        .split(',')
        .filter(|key| !key.is_empty())
        .map(str::to_string)
        .collect()
}

/// A variable `set_var` takes without panicking.
fn valid_env(key: &str, value: &str) -> bool {
    !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0')
}

/// Linux names a replaced binary `… (deleted)`; the new one is at the path.
fn live_exe(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(path) => PathBuf::from(path),
        None => exe,
    }
}

/// zanagsu: `key` as the user's environment had it, before [`apply`] set it
/// for the profile (for a relaunch that must not pin the profile's values).
pub fn user_var(key: &str) -> Option<OsString> {
    ACTIVE
        .get()
        .and_then(|a| a.previous.iter().find(|(k, _)| k == key))
        .map_or_else(|| std::env::var_os(key), |(_, value)| value.clone())
        .filter(|v| !v.is_empty())
}

/// The data folder an app opened in profile `name` would use.
fn data_dir_of(name: &str) -> Option<PathBuf> {
    // A folder the user chose (not this profile) goes to the new app too.
    let user_dir = ACTIVE
        .get()
        .and_then(|a| a.previous.iter().find(|(key, _)| key == DATA_DIR_ENV))
        .map_or_else(
            || std::env::var_os(DATA_DIR_ENV),
            |(_, value)| value.clone(),
        )
        .filter(|dir| !dir.is_empty());
    if let Some(dir) = user_dir {
        return Some(dir.into());
    }
    let profile = resolve(
        Some(name),
        None,
        read_file().as_ref(),
        dirs::home_dir().as_deref(),
        dirs::data_dir().as_deref(),
    );
    profile
        .data_dir
        .or_else(|| dirs::data_dir().map(|dir| dir.join("gentle-shell-gpui")))
}

/// Open the app again in profile `name`. Each profile has its own data
/// folder and so its own single-instance record: the new app starts as a
/// primary right away, without waiting for this one to quit. Refused when
/// `name` would open this same folder (it would only forward back here).
pub fn switch(name: &str) -> Result<std::process::Child, String> {
    if data_dir_of(name) == crate::shared::data_dir::app() {
        return Err(format!(
            "The {name} profile uses this same data folder, so there is nothing to switch to."
        ));
    }
    let exe = crate::app_exe().ok_or("this app's executable is unknown")?;
    let mut command = std::process::Command::new(live_exe(exe));
    command.arg(FLAG).arg(name);
    for (key, value) in ACTIVE.get().map(|a| a.previous.as_slice()).unwrap_or(&[]) {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    command.env_remove(ENV).env_remove(SET_ENV);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command.spawn().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(json: &str) -> ProfilesFile {
        serde_json::from_str(json).unwrap()
    }

    fn pick(cli: Option<&str>, env: Option<&str>, f: Option<&ProfilesFile>) -> AppProfile {
        resolve(
            cli,
            env,
            f,
            Some(Path::new("/home/u")),
            Some(Path::new("/data")),
        )
    }

    #[test]
    fn without_a_file_zanagsu_is_the_default_and_raw_is_upstream() {
        let zanagsu = pick(None, None, None);
        assert_eq!(zanagsu.name, ZANAGSU);
        assert_eq!(
            zanagsu.data_dir,
            Some(PathBuf::from("/data/gentle-shell-gpui-zanagsu"))
        );
        assert_eq!(zanagsu.startup_tab, StartupTab::Terminal);
        assert_eq!(zanagsu.agent_command, "gentle-shell");

        let raw = pick(Some(RAW), None, None);
        assert_eq!(raw.data_dir, None);
        assert_eq!(raw.startup_tab, StartupTab::Agent);
        assert_eq!(raw.agent_command, "gentle-shell");
        assert_eq!(raw.agent_kind, AgentKind::Pi);
    }

    #[test]
    fn claude_is_builtin_and_runs_the_bridge() {
        let claude = pick(Some(CLAUDE), None, None);
        assert_eq!(claude.name, CLAUDE);
        assert_eq!(
            claude.data_dir,
            Some(PathBuf::from("/data/gentle-shell-gpui-claude"))
        );
        assert_eq!(claude.agent_command, CLAUDE_AGENT);
        assert_eq!(claude.agent_kind, AgentKind::Claude);
        assert_eq!(claude.startup_tab, StartupTab::Agent);
        assert_eq!(claude.frame, Frame::Flat);
        // Offered in the chip and the palette, and `--profile claude` works.
        assert!(names(None).contains(&CLAUDE.to_string()));
        assert_eq!(pick(Some(CLAUDE), Some(ZANAGSU), None).name, CLAUDE);
        // `claude` is not `raw`: the patches that skip upstream keep applying.
        assert!(claude.data_dir.is_some());
    }

    #[test]
    fn alt_a_opens_claude_opus_medium_in_zanagsu_and_a_file_changes_it() {
        assert_eq!(
            pick(None, None, None).alt_a.agent(),
            Some(AltAgent {
                model: Some("claude-opus-5-5".into()),
                effort: Some("medium".into()),
            })
        );
        assert_eq!(pick(Some(RAW), None, None).alt_a.agent(), None);
        let f =
            file(r#"{ "profiles": { "zanagsu": { "alt_a_model": "", "alt_a_effort": "high" } } }"#);
        let alt = pick(None, None, Some(&f)).alt_a.agent().unwrap();
        assert_eq!((alt.model, alt.effort.as_deref()), (None, Some("high")));
        let f = file(r#"{ "profiles": { "zanagsu": { "alt_a_agent": "pi" } } }"#);
        assert_eq!(pick(None, None, Some(&f)).alt_a.agent(), None);
    }

    #[test]
    fn the_direct_launch_names_model_and_effort_only_when_set() {
        let agent = pick(None, None, None).alt_a.agent().unwrap();
        assert_eq!(
            direct_args(&agent),
            [
                "--mode",
                "rpc",
                "--model",
                "claude-opus-5-5",
                "--thinking",
                "medium"
            ]
        );
        let bare = AltAgent {
            model: None,
            effort: None,
        };
        assert_eq!(direct_args(&bare), ["--mode", "rpc"]);
    }

    #[test]
    fn a_file_entry_picks_the_agent_kind() {
        let f = file(r#"{ "profiles": { "local": { "agent_kind": "claude" } } }"#);
        assert_eq!(
            pick(Some("local"), None, Some(&f)).agent_kind,
            AgentKind::Claude
        );
        assert_eq!(pick(None, None, Some(&f)).agent_kind, AgentKind::Pi);
    }

    #[test]
    fn cli_beats_env_beats_file_default() {
        let f = file(r#"{ "default": "raw", "profiles": { "work": {} } }"#);
        assert_eq!(pick(Some("work"), Some(ZANAGSU), Some(&f)).name, "work");
        assert_eq!(pick(None, Some(ZANAGSU), Some(&f)).name, ZANAGSU);
        assert_eq!(pick(None, None, Some(&f)).name, RAW);
        assert_eq!(pick(Some("nope"), Some("nada"), Some(&f)).name, RAW);
        assert_eq!(pick(Some("nope"), None, None).name, ZANAGSU);
    }

    #[test]
    fn file_entries_lay_over_the_builtin() {
        let f = file(
            r#"{ "profiles": {
                "zanagsu": { "agent_command": "~/bin/gs-lite", "startup_tab": "claude",
                             "env": { "A": "1" } },
                "raw": { "data_dir": "~/elsewhere" },
                "plain": { "data_dir": "" }
            } }"#,
        );
        let zanagsu = pick(None, None, Some(&f));
        assert_eq!(zanagsu.agent_command, "~/bin/gs-lite");
        assert_eq!(zanagsu.startup_tab, StartupTab::Claude);
        assert_eq!(
            zanagsu.data_dir,
            Some(PathBuf::from("/data/gentle-shell-gpui-zanagsu"))
        );
        assert_eq!(zanagsu.env.get("A").map(String::as_str), Some("1"));
        assert_eq!(
            pick(Some(RAW), None, Some(&f)).data_dir,
            Some(PathBuf::from("/home/u/elsewhere"))
        );
        let plain = pick(Some("plain"), None, Some(&f));
        assert_eq!(plain.data_dir, None);
        assert_eq!(plain.startup_tab, StartupTab::Terminal);
        assert_eq!(names(Some(&f)), [ZANAGSU, CLAUDE, RAW, "plain"]);
    }

    #[test]
    fn inherited_marks_invalid_variables_and_replaced_binaries() {
        assert_eq!(
            inherited_keys(Some("GSG_PROFILE,GENTLE_SHELL_GPUI_DATA_DIR,,A")),
            ["GSG_PROFILE", "GENTLE_SHELL_GPUI_DATA_DIR", "A"]
        );
        assert!(inherited_keys(None).is_empty());
        assert!(valid_env("A_B", "x=y"));
        for (key, value) in [("", "x"), ("A=B", "x"), ("A\0", "x"), ("A", "x\0")] {
            assert!(!valid_env(key, value), "{key:?}");
        }
        assert_eq!(
            live_exe(PathBuf::from("/opt/app/gsg (deleted)")),
            PathBuf::from("/opt/app/gsg")
        );
        assert_eq!(
            live_exe(PathBuf::from("/opt/gsg")),
            PathBuf::from("/opt/gsg")
        );
    }

    #[test]
    fn the_flag_reads_both_spellings() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            flag_value(args(&["/tmp", "--profile", "raw"])),
            Some("raw".into())
        );
        assert_eq!(flag_value(args(&["--profile=work"])), Some("work".into()));
        assert_eq!(flag_value(args(&["-p", "hi"])), None);
    }
}
