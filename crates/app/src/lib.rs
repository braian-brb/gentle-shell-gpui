// zanagsu: the app as a library; main.rs calls `main`, the hot base mounts
// `app::gentle_hot_mount` from a dylib build (zanagsu/hot-app.sh).
#[cfg(feature = "hot")]
extern crate hot_deps;
pub mod app;
mod cli;
mod ctl_cli; // zanagsu
mod features;
mod platform;
mod shared;
mod workspace_cli;

use features::setup;
use gentle_core::workspace_commands;
use platform::instance;

/// Private, exclusively created scratch for tests that build executable fixtures.
#[cfg(test)]
struct TestDir(std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    fn new() -> Self {
        use std::hash::{BuildHasher, RandomState};
        let nonce = RandomState::new().hash_one(std::process::id());
        let path = std::env::temp_dir().join(format!("gentle-test-{nonce:016x}"));
        let dir = &mut std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(dir, 0o700);
        dir.create(&path).unwrap();
        Self(path)
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        // Best effort: a panic here while a failed test unwinds would abort the run.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// zanagsu: an app launched from one of its own agents (a terminal running a
/// session, or a relaunch script an agent wrote) inherits the Engram decision
/// Shell made for that child: the startup policy plus a deliberate
/// `ENGRAM_URL` and `ENGRAM_BIN`. The bundled launcher reads those as an
/// explicit user selection, so it never probes the shared server and disables
/// memory with the "could not verify safe server reuse" notice. Shell's own
/// variables are never the user's choice, so drop them; the launcher then
/// verifies the server itself, exactly as on a desktop launch.
fn drop_inherited_engram_selection() {
    const SHELL_OWNED: [&str; 2] = ["ENGRAM_STARTUP_POLICY", "ENGRAM_STARTUP_NOTICE"];
    if SHELL_OWNED
        .iter()
        .all(|key| std::env::var_os(key).is_none())
    {
        return;
    }
    // The selection Shell sets for that child, and the decision itself.
    for key in [
        "ENGRAM_BIN",
        "ENGRAM_URL",
        "ENGRAM_STARTUP_POLICY",
        "ENGRAM_STARTUP_NOTICE",
    ] {
        // SAFETY: called first thing in `main`, before any other thread.
        unsafe { std::env::remove_var(key) };
    }
}

pub fn main() {
    // Before anything can panic: a crash leaves its trace in `crash.log`.
    features::diagnostics::crash::install();
    // What the diagnostics' startup steps count from.
    shared::diagnostics::mark_launch();
    // `gentle-device …`, `gentle-browser …` and `gentle-screen …` (the
    // agents' commands) and `--diagnostics-report` run here and exit.
    // `--profile X` / `--profile=X` before the command picks the profile
    // (`app_profile::apply` reads it anywhere), never the command.
    let mut args = std::env::args().skip(1).peekable();
    let mut profile_flag = false;
    while let Some(arg) = args.peek() {
        if arg == features::app_profile::FLAG {
            args.next();
            args.next();
        } else if arg.starts_with("--profile=") {
            args.next();
        } else {
            break;
        }
        profile_flag = true;
    }
    // The command then talks to that profile's app (its data folder).
    if profile_flag
        && matches!(
            args.peek().map(String::as_str),
            Some("workspace" | "--tab" | "--device" | "--browser" | "--screen")
        )
    {
        features::app_profile::apply();
    }
    match args.next().as_deref() {
        Some("workspace") => std::process::exit(workspace_cli::run(workspace_commands::parse(
            &args.collect::<Vec<_>>(),
        ))),
        Some("--tab") => std::process::exit(workspace_cli::run(workspace_commands::parse_tab(
            &args.collect::<Vec<_>>(),
        ))),
        Some("--device") => std::process::exit(features::devices::cli::run(args.collect())),
        Some("--browser") => std::process::exit(features::browser::cli::run(args.collect())),
        Some("--screen") => std::process::exit(features::screen::cli::run(args.collect())),
        Some("ctl") => std::process::exit(ctl_cli::run(args.collect())),
        Some(features::diagnostics::REPORT_FLAG) => std::process::exit(
            features::diagnostics::print_report(args.next().map(Into::into)),
        ),
        _ => {}
    }
    // zanagsu: a launch from one of the app's own agents inherits the Engram
    // decision it made for that child; drop it before anything reads it.
    drop_inherited_engram_selection();
    // zanagsu: the hot base's way back to this binary (`GSG_HOT=0`) is for
    // this process only, never for what it starts.
    let hot_off = std::env::var_os("GSG_HOT").is_some_and(|v| v == "0");
    // SAFETY: first thing in `main`, before any other thread.
    unsafe { std::env::remove_var("GSG_HOT") };
    // zanagsu: choose the app profile (data dir, agent, env) before anything reads them.
    features::app_profile::apply();
    // An explicit folder (or `--cwd`, which `gsd` passes) selects or creates
    // the workspace rooted there; without one the last workspace is restored.
    let cli = cli::parse_cli();
    let folder = cli::requested_folder(&cli);
    let prompt = cli.prompt;
    let url = cli.url;
    if let Some(url) = url.as_deref()
        && (url.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")))
    {
        eprintln!("gentle-shell-gpui: --open-url expects an http(s) URL");
        std::process::exit(2);
    }
    // Only one app per user: a second launch hands its request over and exits.
    let request = instance::OpenRequest {
        folder: folder.clone(),
        prompt: prompt.clone(),
        url: url.clone(),
        device: None,
    };
    // `gentle-open` run by an agent shows the page in the app that started
    // the agent, whatever data folder the agent's environment implies.
    if url.is_some() && instance::send(&request) {
        return;
    }
    // zanagsu: the daily launch (profile zanagsu) becomes the hot base when
    // one is built; a second launch hands its request over first (before any
    // window), as `claim` would.
    #[cfg(all(target_os = "linux", not(feature = "hot")))]
    if !hot_off {
        if instance::forward_only(&request) {
            return;
        }
        exec_hot_base();
    }
    #[cfg(not(all(target_os = "linux", not(feature = "hot"))))]
    let _ = hot_off;
    // zanagsu: forward-or-listen under the data folder's launch lock, as the
    // hot base does around its mount's claim: two launches at once never
    // both become the primary.
    let lock = instance::launch_lock();
    let claimed = instance::claim(&request);
    drop(lock);
    let requests = match claimed {
        instance::Role::Forwarded => {
            if shared::diagnostics::requested_at_launch() {
                eprintln!(
                    "gentle-shell-gpui: already running, so this launch records nothing; \
                     quit the app and launch it again to record diagnostics"
                );
            }
            return;
        }
        instance::Role::Primary(requests) => requests,
    };
    prepare_process();
    app::run(folder, prompt, url, requests);
}

/// zanagsu: the daily desktop (`target/dist/gentle-shell-gpui` in profile
/// zanagsu, also what the old close/open reload relaunches) runs in hot mode
/// when `target/hot-daily/live` holds a base and an app (ZANAGSU.md, patch 16): it
/// execs `zanagsu/hot-app.sh run` with `GSG_HOT_DIST` = this binary, which
/// the base execs back with `GSG_HOT=0` when the hot app fails to load.
#[cfg(all(target_os = "linux", not(feature = "hot")))]
fn exec_hot_base() {
    use std::os::unix::process::CommandExt as _;
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let zanagsu = features::app_profile::active().name == "zanagsu";
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dist) = exe.parent().filter(|d| d.ends_with("target/dist")) else {
        return;
    };
    let (Some(target), true) = (dist.parent(), zanagsu) else {
        return;
    };
    let Some(repo) = target.parent() else {
        return;
    };
    let script = repo.join("zanagsu/hot-app.sh");
    // update.sh installs the daily build there (never a dev build: those go
    // to target/hot).
    let out = target.join("hot-daily/live");
    if !(script.is_file()
        && out.join("hot-app-base").is_file()
        && out.join("libgentle_shell_gpui.so").is_file())
    {
        return;
    }
    let err = std::process::Command::new("/bin/sh")
        .arg(&script)
        .arg("run")
        .args(&args)
        .env("HOT_DAILY", "1")
        .env("GSG_HOT_DIST", &exe)
        .exec();
    eprintln!("gentle-shell-gpui: hot base not started ({err}); normal launch");
}

/// zanagsu: the hot mount's share of `main` (the base skips it): this
/// build's statics learn the profile the process already applied, and on
/// the first mount of the process the instance claim (a second launch hands
/// its request over and this process exits before showing anything) and the
/// launch's folder, --prompt and --open-url.
#[cfg(feature = "hot")]
pub(crate) fn hot_main(first: bool) {
    features::app_profile::adopt();
    if !first {
        return;
    }
    let cli = cli::parse_cli();
    // A relaunch for a new base (the base's exec, same args) restores the
    // last workspace: the launch's folder, prompt and URL were already used.
    let relaunch = gentle_keep::process::get::<bool>("hot-relaunch").unwrap_or(false);
    if relaunch {
        eprintln!("gentle-shell-gpui: relaunched for a new hot base; restoring the last workspace");
    }
    let request = if relaunch {
        instance::OpenRequest {
            folder: None,
            prompt: None,
            url: None,
            device: None,
        }
    } else {
        instance::OpenRequest {
            folder: cli::requested_folder(&cli),
            prompt: cli.prompt.clone(),
            url: cli.url.clone(),
            device: None,
        }
    };
    let claimed = instance::claim_raw(&request);
    // The launch lock the daily base took before loading this build.
    // (std types only: the same in the base and every build.)
    type Held = std::sync::Arc<std::sync::Mutex<Option<std::fs::File>>>;
    if let Some(lock) = gentle_keep::process::get::<Held>("hot-launch-lock")
        && let Ok(mut file) = lock.lock()
    {
        file.take();
    }
    match claimed {
        instance::RawRole::Forwarded => std::process::exit(0),
        // The listener thread (code of this first build, never unloaded)
        // feeds this channel; every build's mount reads it.
        instance::RawRole::Primary(requests) => gentle_keep::process::set(HOT_REQUESTS, requests),
    }
    FIRST_LAUNCH.with(|f| *f.borrow_mut() = Some((request.folder, request.prompt, request.url)));
}

#[cfg(feature = "hot")]
const HOT_REQUESTS: &str = "gsg-instance-requests";

#[cfg(feature = "hot")]
type FirstLaunch = (Option<std::path::PathBuf>, Option<String>, Option<String>);

#[cfg(feature = "hot")]
thread_local! {
    static FIRST_LAUNCH: std::cell::RefCell<Option<FirstLaunch>> = const { std::cell::RefCell::new(None) };
}

/// zanagsu: the first launch's folder, prompt and URL, once (first mount).
#[cfg(feature = "hot")]
pub(crate) fn take_first_launch() -> Option<FirstLaunch> {
    FIRST_LAUNCH.with(|f| f.borrow_mut().take())
}

/// zanagsu: the raw requests from later launches (`instance::claim_raw`).
#[cfg(feature = "hot")]
pub(crate) fn hot_requests() -> Option<async_channel::Receiver<instance::Raw>> {
    gentle_keep::process::get(HOT_REQUESTS)
}

/// zanagsu: whether this process already ran its once-per-process setup
/// (`gentle_hot_mount`); then marks it done.
#[cfg(feature = "hot")]
pub(crate) fn hot_first_mount() -> bool {
    let first = gentle_keep::process::get::<bool>("gsg-hot-prepared").is_none();
    gentle_keep::process::set("gsg-hot-prepared", true);
    first
}

/// zanagsu: the binary the agents' commands and tools run: target/dist's
/// in the daily hot desktop (the base passes it in gentle-keep, `hot-dist`;
/// it serves `--device`, `--browser`, `--screen` and `--open-url` without
/// exec'ing the base), this executable otherwise.
pub(crate) fn app_exe() -> Option<std::path::PathBuf> {
    #[cfg(feature = "hot")]
    if let Some(dist) = gentle_keep::process::get::<std::path::PathBuf>("hot-dist") {
        return Some(dist);
    }
    std::env::current_exe().ok()
}

/// zanagsu: process setup after the instance claim; the hot mount runs it too.
pub(crate) fn prepare_process() {
    // The login PATH the last launch read: the first agent starts on it
    // while the login shell runs again in the background.
    pi_rpc::set_login_path_file(shared::data_dir::app().map(|dir| dir.join("login-path.json")));
    // Windows can't rename a folder a process works in, and a shortcut may
    // start the app in its install folder: work from a neutral folder so an
    // update can replace the install. The first tab still opens where the
    // app was launched (`cli::default_cwd`).
    cli::remember_launch_dir();
    #[cfg(windows)]
    {
        if let Some(dir) = pi_rpc::neutral_dir()
            && let Err(error) = std::env::set_current_dir(dir)
        {
            eprintln!(
                "Could not leave the launch folder for {}: {error}",
                dir.display()
            );
        }
    }
    // `gentle-open` and `gentle-device` live in the toolchain folder the
    // agents get on PATH; create them before that PATH is computed.
    platform::shims::install();
    platform::gsd::refresh();
    // What every agent is told about opening pages and devices in the app.
    pi_rpc::set_system_prompt(features::devices::agent_instructions(
        setup::devices::prefs(),
    ));
    // The generative UI extension (`gentle_ui` tool) every agent loads, the
    // `browser` and `screen` tools, and the canvas tools (active only in an
    // agent opened beside a canvas).
    pi_rpc::set_extensions(
        features::genui::install()
            .into_iter()
            .chain(features::browser::install_extension())
            .chain(features::screen::install_extension())
            .chain(features::canvas::install_extension())
            .collect(),
    );
    // Toolchains onboarding installed into the app's own folders.
    setup::apply_toolchain_path();
    // Gentle Shell 4.7's own install moved its config folder without copying
    // the old one: bring profiles, routing and preferences along once.
    match pi_rpc::adopt_standalone_config() {
        Ok(copied) if !copied.is_empty() => {
            eprintln!(
                "Copied {} Gentle Shell settings to its new config folder",
                copied.len()
            )
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("Could not copy Gentle Shell's settings to its new folder: {error}")
        }
    }
}
