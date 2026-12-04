//! zanagsu: the fixed base of the real app's hot mode (copy of crates/hot
//! hot-base). Owns the Application and the window; mounts the app from
//! `libgentle_shell_gpui.so` (`gentle_hot_mount` replaces the window's root)
//! and, when that file changes, loads the new build into the SAME window.
//! Old builds are never unloaded.
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use hot_deps::gpui_kit::*;
use hot_deps::libloading;

type Mount = fn(&mut Window, &mut App) -> AnyView;
type Unmount = fn(&mut App);

/// One loaded build: its mount and its unmount (saves the layout).
#[derive(Clone, Copy)]
struct Build {
    mount: Mount,
    unmount: Option<Unmount>,
}

enum LoadErr {
    Copy(String),
    Open(String),
    /// A build linked against another stable part (gpui, the lockfile, the
    /// compiler...): only a relaunch of the base can mount it.
    OtherBase(String),
}

/// zanagsu: what the window holds between two builds. It paints the theme's
/// background (a frame of it, if one is ever shown, is never black), though a
/// reload never presents it: the swap draws it off screen (`swap_root`).
struct Placeholder;
impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use hot_deps::gpui_kit::component::ActiveTheme as _;
        div().size_full().bg(cx.theme().background)
    }
}

/// zanagsu: the old build's root goes and the views its last frame held are
/// let go now: one draw of the placeholder, never presented, takes the old
/// frame's place (the screen keeps showing the old build until the new one
/// draws). It waited 200 ms for a presented placeholder frame instead: a black
/// frame of 130-270 ms in every reload (fluidez #30).
fn swap_root(window: &mut Window, cx: &mut App) {
    window.replace_root(cx, |_, _| Placeholder);
    window.draw(cx).clear(cx);
}

/// zanagsu: the app .so watched with inotify on a thread of its own (its
/// folder, and the folder above for update.sh's swap of the whole `live`
/// folder). Each event says whether the .so came in by rename (whole: load
/// it now) or was written in place (a dev build: wait until it is quiet).
/// `None` if inotify can't start: the caller polls as before.
fn watch_app(path: &Path) -> Option<async_channel::Receiver<bool>> {
    use std::ffi::CString;
    use std::io::Read as _;
    use std::os::fd::FromRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;
    unsafe extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, path: *const std::ffi::c_char, mask: u32) -> i32;
    }
    const IN_CLOSE_WRITE: u32 = 0x8;
    const IN_MOVED_TO: u32 = 0x80;
    const IN_CREATE: u32 = 0x100;
    const IN_DELETE_SELF: u32 = 0x400;
    const IN_MOVE_SELF: u32 = 0x800;
    const IN_IGNORED: u32 = 0x8000;
    const IN_CLOEXEC: i32 = 0o2000000;
    let dir = path.parent()?.to_path_buf();
    let up = dir.parent()?.to_path_buf();
    let file = path.file_name()?.to_os_string();
    let dir_name = dir.file_name()?.to_os_string();
    let fd = unsafe { inotify_init1(IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let add = move |p: &Path, mask: u32| -> i32 {
        let c = CString::new(p.as_os_str().as_bytes()).unwrap_or_default();
        unsafe { inotify_add_watch(fd, c.as_ptr(), mask) }
    };
    let mut wd = add(
        &dir,
        IN_CLOSE_WRITE | IN_MOVED_TO | IN_CREATE | IN_DELETE_SELF | IN_MOVE_SELF,
    );
    let up_wd = add(&up, IN_MOVED_TO | IN_CREATE);
    if wd < 0 {
        unsafe { drop(std::fs::File::from_raw_fd(fd)) };
        return None;
    }
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("hot-watch".into())
        .spawn(move || {
            let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let Ok(n) = f.read(&mut buf) else { return };
                let mut i = 0;
                while i + 16 <= n {
                    let w = i32::from_ne_bytes(buf[i..i + 4].try_into().unwrap());
                    let mask = u32::from_ne_bytes(buf[i + 4..i + 8].try_into().unwrap());
                    let len = u32::from_ne_bytes(buf[i + 12..i + 16].try_into().unwrap()) as usize;
                    let raw = &buf[i + 16..(i + 16 + len).min(n)];
                    let name = std::ffi::OsStr::from_bytes(
                        &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())],
                    );
                    i += 16 + len;
                    let event =
                        if w == wd && mask & (IN_DELETE_SELF | IN_MOVE_SELF | IN_IGNORED) != 0 {
                            // The folder itself went (update.sh's exchange): watch
                            // the one that has its name now.
                            wd = add(
                                &dir,
                                IN_CLOSE_WRITE
                                    | IN_MOVED_TO
                                    | IN_CREATE
                                    | IN_DELETE_SELF
                                    | IN_MOVE_SELF,
                            );
                            Some(true)
                        } else if w == wd && name == file {
                            Some(mask & IN_MOVED_TO != 0)
                        } else if w == up_wd && name == dir_name {
                            wd = add(
                                &dir,
                                IN_CLOSE_WRITE
                                    | IN_MOVED_TO
                                    | IN_CREATE
                                    | IN_DELETE_SELF
                                    | IN_MOVE_SELF,
                            );
                            Some(true)
                        } else {
                            None
                        };
                    if let Some(whole) = event
                        && tx.send_blocking(whole).is_err()
                    {
                        return;
                    }
                }
            }
        })
        .ok()?;
    Some(rx)
}

/// The app .so next to this base, worked out once at start. update.sh's
/// install swaps live.next with live and deletes live.next: from then on
/// /proc/self/exe says ".../live.next/hot-app-base (deleted)", and asking it
/// again sent every reload to a folder that no longer exists.
fn app_path() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        std::env::var_os("HOT_APP_LIB")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap()
                    .with_file_name("libgentle_shell_gpui.so")
            })
    })
    .clone()
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// zanagsu: where each load's copy of the .so goes: `hot-loaded` beside the
/// app's folder (target/hot-daily/hot-loaded), on the build's disk. In /tmp
/// (tmpfs) a deleted copy that stays mapped keeps all its pages in RAM: 87 MB
/// more per reload, for the life of the desktop. On disk they are page cache
/// the kernel can drop (and btrfs copies by reflink). Copies a dead base left
/// (killed between copy and delete) go at start.
fn load_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = app_path()
            .parent()
            .and_then(Path::parent)
            .map(|d| d.join("hot-loaded"));
        let Some(dir) = dir.filter(|d| std::fs::create_dir_all(d).is_ok()) else {
            return std::env::temp_dir();
        };
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let pid = name
                .strip_prefix("hot-app-")
                .and_then(|r| r.split('-').next());
            if pid.is_some_and(|p| !Path::new("/proc").join(p).exists()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        dir
    })
    .clone()
}

/// Copies the .so to a fresh name (dlopen caches by path), loads it and checks
/// its `HOT_UI_BASE_ID` before running any of its code. A failing dlopen (the
/// new build wants symbols of another libhot_deps.so) also means relaunch.
fn load(libs: &mut Vec<libloading::Library>) -> Result<Build, LoadErr> {
    let (lib, build) = open(libs.len() + 1);
    libs.extend(lib);
    build
}

/// zanagsu: `load` without the list, for any thread: load `k`'s copy and
/// dlopen, and the library to keep (never unloaded: its statics may already
/// be in use), if any. Reloads run it on the background executor: the copy
/// (2-44 ms) and the dlopen of the 88 MB .so (68-143 ms) held the UI thread
/// in every reload (fluidez #51); only the mount stays there.
fn open(k: usize) -> (Option<libloading::Library>, Result<Build, LoadErr>) {
    let src = app_path();
    let dst = load_dir().join(format!("hot-app-{}-{k}.so", std::process::id()));
    if let Err(e) = std::fs::copy(&src, &dst) {
        return (
            None,
            Err(LoadErr::Copy(format!("copy {}: {e}", src.display()))),
        );
    }
    let lib = unsafe { libloading::Library::new(&dst) };
    let _ = std::fs::remove_file(&dst);
    let lib = match lib {
        Ok(lib) => lib,
        Err(e) => return (None, Err(LoadErr::Open(e.to_string()))),
    };
    let id = match unsafe { lib.get::<*const [u8; 16]>(b"HOT_UI_BASE_ID\0") } {
        Ok(s) => unsafe { **s },
        Err(e) => return (None, Err(LoadErr::Open(e.to_string()))),
    };
    if id != hot_deps::base_id() {
        return (
            Some(lib),
            Err(LoadErr::OtherBase(
                String::from_utf8_lossy(&id).into_owned(),
            )),
        );
    }
    let mount: Mount = match unsafe { lib.get::<Mount>(b"gentle_hot_mount\0") } {
        Ok(s) => *s,
        Err(e) => return (None, Err(LoadErr::Open(e.to_string()))),
    };
    let unmount = unsafe { lib.get::<Unmount>(b"gentle_hot_unmount\0") }
        .ok()
        .map(|s| *s);
    (Some(lib), Ok(Build { mount, unmount }))
}

/// zanagsu: the pages of load `k` (its copy, deleted but still mapped) go back
/// to the kernel (`MADV_PAGEOUT`): an old build is never unloaded and its
/// ~30 MB stayed in the desktop's Pss after every reload (fluidez #41). Its
/// code is still there if something of it runs again (read back from the
/// copy). Build 1 stays: the assets come from it.
fn page_out(k: usize) {
    unsafe extern "C" {
        fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: i32) -> i32;
    }
    const MADV_PAGEOUT: i32 = 21;
    if k <= 1 {
        return;
    }
    let name = format!("/hot-app-{}-{k}.so", std::process::id());
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
        return;
    };
    for line in maps.lines().filter(|l| l.contains(&name)) {
        let Some((a, b)) = line
            .split_whitespace()
            .next()
            .and_then(|r| r.split_once('-'))
        else {
            continue;
        };
        let (Ok(a), Ok(b)) = (usize::from_str_radix(a, 16), usize::from_str_radix(b, 16)) else {
            continue;
        };
        unsafe { madvise(a as *mut _, b - a, MADV_PAGEOUT) };
    }
}

/// zanagsu: the reload log the normal app's live reload writes too
/// (`workspace/hot_reload.rs`): the daily desktop is launched by the
/// compositor, so nobody reads the base's stderr.
fn log_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("gentle-shell-gpui-reload.log")
}

/// zanagsu: a line of the base for stderr and the reload log; `alert` (a
/// reload that failed, a relaunch waiting) also goes to notify-send, so a
/// build that never shows up says why instead of failing in silence.
fn report(msg: &str, alert: bool) {
    use std::io::Write as _;
    eprintln!("hot-app-base: {msg}");
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = writeln!(f, "{secs} hot-app-base pid {}: {msg}", std::process::id());
    }
    // Spawned here (a fallback execs right after) and reaped off this thread.
    if alert
        && let Ok(mut child) = std::process::Command::new("notify-send")
            .args(["--app-name=Gentle Shell", "Gentle Shell (hot)", msg])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    {
        std::thread::spawn(move || child.wait());
    }
}

/// zanagsu: the agent tabs of the mounted builds, each saying whether a turn
/// runs there (`None` once its view is gone). `session/mod.rs` registers them
/// under `HOT_BUSY`; same type on both sides (gpui is stable).
type HotBusy = std::rc::Rc<std::cell::RefCell<Vec<Box<dyn Fn(&App) -> Option<bool>>>>>;
const HOT_BUSY: &str = "hot-busy-agents";

/// zanagsu: agent turns running in this desktop (Pi, Alt+A; follow tabs run
/// in zterm and don't count), which a relaunch (exec) would cut.
fn busy_agents(cx: &App) -> usize {
    let Some(list) = hot_deps::gentle_keep::ui_thread::get::<HotBusy>(HOT_BUSY) else {
        return 0;
    };
    let mut turns = 0;
    list.borrow_mut().retain(|running| match running(cx) {
        Some(on) => {
            turns += usize::from(on);
            true
        }
        None => false,
    });
    turns
}

/// zanagsu: the terminals of this desktop running a command: their shell is a
/// child of this process leading its session on a tty whose foreground group
/// is another one (`cargo build` under fish). A relaunch (exec) closes their
/// pty and the command gets SIGHUP. Named by the foreground command.
fn busy_terminals() -> Vec<String> {
    let me = std::process::id().to_string();
    let mut out = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let pid = entry.file_name().to_string_lossy().into_owned();
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        // After the command's name: state ppid pgrp session tty_nr tpgid.
        let f: Vec<&str> = stat
            .rsplit_once(')')
            .map_or("", |(_, r)| r)
            .split_whitespace()
            .collect();
        if f.len() < 6 || f[1] != me || f[3] != pid || f[4] == "0" || f[5] == f[2] || f[5] == "-1" {
            continue;
        }
        let cmd = std::fs::read_to_string(format!("/proc/{}/comm", f[5])).unwrap_or_default();
        out.push(format!("a terminal runs {}", cmd.trim()));
    }
    out
}

/// zanagsu: how long a relaunch waits for the terminals and turns to end
/// (`GS_RELOAD_CAP_SECS`, as the normal app's live reload; 10 min).
fn relaunch_cap() -> Duration {
    let secs = std::env::var("GS_RELOAD_CAP_SECS")
        .ok()
        .and_then(|v| v.parse().ok());
    Duration::from_secs(secs.unwrap_or(600))
}

/// zanagsu: `exe_base_id` off the UI thread (it starts the base binary,
/// which loads the 148 MB libhot_deps.so).
async fn base_on_disk(cx: &mut AsyncApp, exe: &Path) -> Option<String> {
    let exe = exe.to_path_buf();
    cx.background_executor()
        .spawn(async move { exe_base_id(&exe) })
        .await
}

fn exe_base_id(exe: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    if let Some(ld) = lib_path() {
        cmd.env("LD_LIBRARY_PATH", ld);
    }
    let out = cmd.arg("--base-id").output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && id.len() == 16).then_some(id)
}

struct Assets(Box<dyn AssetSource>);
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        self.0.load(path)
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        self.0.list(path)
    }
}

/// The app's assets (icons) from the first build, which is never unloaded.
fn assets(lib: &libloading::Library) -> Assets {
    type F = fn() -> Box<dyn AssetSource>;
    let f: F = *unsafe { lib.get::<F>(b"gentle_hot_assets\0") }.expect("gentle_hot_assets");
    Assets(f())
}

/// The first build's `gentle_hot_windowing` (`platform::display::windowing`).
fn windowing(lib: &libloading::Library) -> Option<WindowingRequest> {
    type F = fn() -> Option<WindowingRequest>;
    let f: F = *unsafe { lib.get::<F>(b"gentle_hot_windowing\0") }.ok()?;
    f()
}

fn daily() -> bool {
    hot_deps::gentle_keep::process::get::<PathBuf>("hot-dist").is_some()
}

/// zanagsu: the library path the launch script set (the base's own libs and
/// libstd), kept for the base's own execs (`--base-id`, relaunch) and taken
/// out of the environment the app's terminals and agents inherit.
fn lib_path() -> Option<std::ffi::OsString> {
    hot_deps::gentle_keep::process::get::<std::ffi::OsString>("hot-ld-library-path")
}

/// zanagsu: the daily desktop's way out of hot mode: exec the normal binary.
fn fallback(dist: Option<std::ffi::OsString>, why: &str) -> ! {
    let dist = dist.expect("daily");
    report(
        &format!(
            "hot app not loaded ({why}); exec {} with GSG_HOT=0",
            PathBuf::from(&dist).display()
        ),
        true,
    );
    let err = std::process::Command::new(&dist)
        .args(std::env::args_os().skip(1))
        .env("GSG_HOT", "0")
        .exec();
    panic!("hot-app-base: exec of the normal binary failed: {err}");
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--base-id") {
        println!("{}", hot_deps::BASE_ID);
        return;
    }
    // The hot mount skips main's instance claim and profile: never let it
    // touch the daily app's data folder.
    // zanagsu: the daily desktop (GSG_HOT_DIST, set by target/dist's launch)
    // uses its profile's real data and claims the instance in the mount.
    let daily = std::env::var_os("GSG_HOT_DIST");
    // One inherited from a terminal of the daily app (its profile set it,
    // GSG_PROFILE_SET lists it) is the daily app's folder too.
    let inherited_dir = std::env::var("GSG_PROFILE_SET")
        .is_ok_and(|set| set.split(',').any(|k| k == "GENTLE_SHELL_GPUI_DATA_DIR"));
    if daily.is_none()
        && (std::env::var_os("GENTLE_SHELL_GPUI_DATA_DIR").is_none() || inherited_dir)
    {
        eprintln!(
            "hot-app-base: set GENTLE_SHELL_GPUI_DATA_DIR to a data folder of its own (never the daily app's)"
        );
        std::process::exit(2);
    }
    // zanagsu: a relaunch for a new base (below): the first mount restores
    // the last workspace instead of reusing the launch's folder, prompt, URL.
    if std::env::var_os("GSG_HOT_RELAUNCH").is_some() {
        hot_deps::gentle_keep::process::set("hot-relaunch", true);
    }
    // What the launch passed for the base alone stays here (gentle-keep's
    // process store, read by the base and the mount), out of the environment
    // every terminal and agent of the app inherits. `GENTLE_HOT_PREPARED`:
    // left by older builds.
    if let Some(dist) = &daily {
        hot_deps::gentle_keep::process::set("hot-dist", PathBuf::from(dist));
    }
    if let Some(ld) = std::env::var_os("LD_LIBRARY_PATH") {
        hot_deps::gentle_keep::process::set("hot-ld-library-path", ld);
    }
    for key in [
        "GSG_HOT_DIST",
        "HOT_PROFILE",
        "HOT_DAILY",
        "LD_LIBRARY_PATH",
        "GENTLE_HOT_PREPARED",
        "GSG_HOT_RELAUNCH",
    ] {
        // SAFETY: first thing in main, single-threaded.
        unsafe { std::env::remove_var(key) };
    }
    // Before a rebuild replaces it (then /proc/self/exe says "(deleted)").
    let exe = std::env::current_exe().unwrap();
    // zanagsu: a daily base outside update.sh's install dir (the old
    // target/hot/hot layout, which dev builds also write) goes back through
    // target/dist's launch, which execs the installed one.
    if let Some(dist) = &daily
        && !exe
            .parent()
            .is_some_and(|d| d.ends_with("target/hot-daily/live"))
    {
        eprintln!(
            "hot-app-base: daily base outside target/hot-daily/live; back through {}",
            PathBuf::from(dist).display()
        );
        let err = std::process::Command::new(dist)
            .args(std::env::args_os().skip(1))
            .exec();
        panic!("hot-app-base: exec of the normal binary failed: {err}");
    }
    // zanagsu: the daily desktop's launch lock (instance.lock in its data
    // folder) from here to the first mount's claim (lib.rs `hot_main`): a
    // second launch started meanwhile waits and then forwards to this one.
    if daily.is_some()
        && let Some(dir) = std::env::var_os("GENTLE_SHELL_GPUI_DATA_DIR").filter(|d| !d.is_empty())
    {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("instance.lock"))
            && file.lock().is_ok()
        {
            let held: std::sync::Arc<std::sync::Mutex<Option<std::fs::File>>> =
                std::sync::Arc::new(std::sync::Mutex::new(Some(file)));
            hot_deps::gentle_keep::process::set("hot-launch-lock", held);
        }
    }
    let mut libs = Vec::new();
    let first = match load(&mut libs) {
        Ok(b) => b,
        // The daily desktop never stays closed: back to the normal binary
        // (close/open reloads) when the hot app doesn't load.
        Err(LoadErr::Copy(e) | LoadErr::Open(e)) if daily.is_some() => fallback(daily, &e),
        Err(LoadErr::OtherBase(id)) if daily.is_some() => {
            fallback(daily, &format!("app for base {id}"))
        }
        Err(LoadErr::Copy(e) | LoadErr::Open(e)) => panic!("hot-app-base: first load: {e}"),
        Err(LoadErr::OtherBase(id)) => panic!(
            "hot-app-base: first load: the app is for base {id}, this is {} (run zanagsu/hot-app.sh)",
            hot_deps::BASE_ID
        ),
    };
    eprintln!(
        "hot-app-base: pid {} base {} loaded build 1",
        std::process::id(),
        hot_deps::BASE_ID
    );
    let assets = assets(&libs[0]);
    let app = application().with_assets(assets);
    // zanagsu: the daily desktop's windowing, as the normal app's (XWayland
    // under a Wayland session, for the embedded browser): the first build says.
    let app = match daily.is_some().then(|| windowing(&libs[0])).flatten() {
        Some(request) => app.with_windowing(request),
        None => app,
    };
    app.run(move |cx: &mut App| {
        // zanagsu: with the patched gpui (HOT_METADATA=const, --cfg
        // gentle_hot_gen) every task spawned outside stable mode dies at the
        // next reset; the base, the Kit and what gentle-keep parks are stable
        // (parked terminals and agents run on std threads, not gpui tasks).
        #[cfg(gentle_hot_gen)]
        hot::enable();
        #[cfg(gentle_hot_gen)]
        hot::stable(|| run_stable(cx, exe, libs, first));
        #[cfg(not(gentle_hot_gen))]
        run_stable(cx, exe, libs, first);
    });
}

/// The Kit's globals, actions and theme: once at start and after every reset
/// (which empties them), always in stable mode.
fn init_stable(cx: &mut App) {
    #[cfg(gentle_hot_gen)]
    hot::stable(|| gpui_kit::init(cx));
    #[cfg(not(gentle_hot_gen))]
    gpui_kit::init(cx);
}

/// Runs `f` as UI code of the current generation.
fn ui_mode<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(gentle_hot_gen)]
    return hot::ui(f);
    #[cfg(not(gentle_hot_gen))]
    f()
}

/// Mounts a build in UI mode: its tasks die at the next reset. zanagsu: a new
/// mount generation first (`gentle_keep::mount_generation`): without the
/// reset, the old build's loops end by it.
fn mount_ui(build: &Build, window: &mut Window, cx: &mut App) {
    hot_deps::gentle_keep::next_mount_generation();
    #[cfg(gentle_hot_gen)]
    hot::ui(|| (build.mount)(window, cx));
    #[cfg(not(gentle_hot_gen))]
    (build.mount)(window, cx);
}

fn run_stable(cx: &mut App, exe: PathBuf, mut libs: Vec<libloading::Library>, first: Build) {
    {
        init_stable(cx);
        // Closing the last window ends the process, as the normal app (each
        // mount sets the window's should-close question and Ctrl+Q).
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(1280.), px(820.)), cx)),
            // The daily desktop keeps the normal app's id (window rules).
            app_id: Some(
                if daily() {
                    "dev.gentle-shell.gpui"
                } else {
                    "dev.gentle-shell.gpui.hot"
                }
                .into(),
            ),
            titlebar: Some(TitlebarOptions {
                title: Some(
                    if daily() {
                        "Gentle Shell"
                    } else {
                        "Gentle Shell (hot)"
                    }
                    .into(),
                ),
                ..Default::default()
            }),
            // The daily desktop's frame, as the normal app's (app/mod.rs).
            window_min_size: daily().then(|| size(px(720.), px(480.))),
            // Fluidez 60: no 30 fps cap while another window has the focus
            // (the desktop is watched while typing in zterm) or in power saver.
            inactive_frame_interval: None,
            low_power_frame_interval: None,
            // Fluidez 60: no thermal 16.7 ms interval; the desktop follows the
            // monitor's rate (DP-4 at 75 Hz) instead of capping at 60.
            thermal_frame_interval: None,
            window_background: if daily() {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::default()
            },
            ..Default::default()
        };
        let handle: AnyWindowHandle = cx
            .open_window(options, |_, cx| cx.new(|_| Placeholder))
            .unwrap()
            .into();
        let _ = handle.update(cx, |_, window, cx| {
            mount_ui(&first, window, cx);
        });
        cx.activate(true);
        let path = app_path();
        cx.spawn(async move |cx| {
            let mut seen = mtime(&path);
            let mut current = first;
            let tick = Duration::from_millis(300);
            // zanagsu: inotify instead of a look every 300 ms and 500 ms more
            // once it changed (~650 ms of fixed waits per reload, fluidez #35).
            // A rename (update.sh, the e2e) loads at once; a write in place
            // waits until 150 ms pass without another event. A look every 5 s
            // stays for an event that never came.
            let events = watch_app(&path);
            loop {
                match &events {
                    Some(rx) => {
                        let ev = smol::future::or(async { rx.recv().await.ok() }, async {
                            cx.background_executor().timer(Duration::from_secs(5)).await;
                            None
                        })
                        .await;
                        if ev == Some(false) {
                            loop {
                                let more = smol::future::or(async { rx.recv().await.ok() }, async {
                                    cx.background_executor().timer(Duration::from_millis(150)).await;
                                    None
                                })
                                .await;
                                match more {
                                    Some(true) => break,
                                    Some(false) => continue,
                                    None => break,
                                }
                            }
                        }
                        while rx.try_recv().is_ok() {}
                        if mtime(&path) == seen {
                            continue;
                        }
                    }
                    None => {
                        cx.background_executor().timer(tick).await;
                        if mtime(&path) == seen {
                            continue;
                        }
                        cx.background_executor().timer(Duration::from_millis(500)).await;
                    }
                }
                seen = mtime(&path);
                let k = libs.len() + 1;
                let t_load = Instant::now();
                let (lib, loaded) = cx.background_executor().spawn(async move { open(k) }).await;
                let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;
                libs.extend(lib);
                let (reason, want) = match loaded {
                    Ok(next) => {
                        let n = libs.len();
                        let t_ui = Instant::now();
                        // 1. The old build saves its layout; 2. its root goes
                        // with `reloading` on, so its terminals and agents park
                        // (this update's end releases the entities); 3. the new
                        // build mounts and takes them back; 4. the new build
                        // ends what no pane of its layout will take (gentle_keep::retain).
                        // As code of the old build: what its drops spawn dies at the reset.
                        let r = handle.update(cx, |_, window, cx| ui_mode(|| {
                            if let Some(unmount) = current.unmount {
                                unmount(cx);
                            }
                            hot_deps::gentle_keep::set_reloading(true);
                            // The last frame drawn still holds the shown views:
                            // one draw of the placeholder releases them (and they
                            // park at this update's end), with no frame shown and
                            // no wait (no await from here to the new mount).
                            swap_root(window, cx);
                        }));
                        // Every view of the old build is gone (parked, with the old
                        // globals still there): gpui forgets its tasks, callbacks,
                        // globals and frame state (outside any window update; it
                        // also resets the window), the Kit comes back, then the new
                        // build mounts in UI mode.
                        #[cfg(gentle_hot_gen)]
                        if r.is_ok() {
                            cx.update(|cx| {
                                cx.hot_reset();
                                init_stable(cx);
                            });
                        }
                        let r = r.and_then(|_| {
                            handle.update(cx, |_, window, cx| {
                                hot_deps::gentle_keep::set_reloading(false);
                                mount_ui(&next, window, cx);
                                window.refresh();
                            })
                        });
                        hot_deps::gentle_keep::set_reloading(false);
                        let ui_ms = t_ui.elapsed().as_secs_f64() * 1000.0;
                        current = next;
                        // zanagsu: again at ~5 and ~30 s: what the old build
                        // still ran right after the swap (its drops, the last
                        // tasks) read its pages back in (fluidez #41).
                        if r.is_ok() {
                            let bg = cx.background_executor().clone();
                            bg.clone()
                                .spawn(async move {
                                    page_out(n - 1);
                                    bg.timer(Duration::from_secs(5)).await;
                                    page_out(n - 1);
                                    bg.timer(Duration::from_secs(25)).await;
                                    page_out(n - 1);
                                })
                                .detach();
                        }
                        match r {
                            Ok(()) => report(
                                &format!("reloaded build {n} in the same window (copy+dlopen {load_ms:.1} ms off the UI thread, unmount+mount {ui_ms:.1} ms on it)"),
                                false,
                            ),
                            Err(e) => report(&format!("build {n} did not mount: {e}"), true),
                        }
                        continue;
                    }
                    Err(LoadErr::Copy(e)) => {
                        report(&format!("reload failed, keeping the old app: {e}"), true);
                        continue;
                    }
                    Err(LoadErr::OtherBase(id)) => {
                        (format!("the new app is for base {id}, this is {}", hot_deps::BASE_ID), id)
                    }
                    // zanagsu: a build that doesn't open relaunches only when
                    // the base on disk is already another one (the new app
                    // wants its libhot_deps.so). Else it is a .so half written
                    // (dev builds write it in place) or broken: the old app
                    // stays and the next build retries (`seen` has this one).
                    // It waited 10 min for a base that was never coming,
                    // deaf to the builds that came meanwhile.
                    Err(LoadErr::Open(e)) => match base_on_disk(cx, &exe).await {
                        Some(id) if id != hot_deps::BASE_ID => {
                            (format!("dlopen of the new app failed ({e}); the base on disk is {id}"), id)
                        }
                        _ => {
                            report(&format!("reload failed, keeping the old app until the next build: dlopen: {e}"), true);
                            continue;
                        }
                    },
                };
                // Relaunch: wait (up to 10 min) for a base binary with the new
                // fingerprint, then exec it (same pid, a new window). A newer
                // app build meanwhile goes back to loading it.
                report(&format!("{reason}; waiting for the new hot-app-base to relaunch"), false);
                let start = Instant::now();
                let ready = loop {
                    if base_on_disk(cx, &exe).await.as_ref() == Some(&want) {
                        break true;
                    }
                    if mtime(&path) != seen {
                        report("a newer app build came while waiting for the base: loading it", false);
                        break false;
                    }
                    if start.elapsed() > Duration::from_secs(600) {
                        report("no new base after 10 min, keeping the old app", true);
                        break false;
                    }
                    cx.background_executor().timer(tick).await;
                };
                if !ready {
                    continue;
                }
                // zanagsu: the exec ends every process of this one: the
                // terminals' shells (pty closed) and the agents' backends.
                // It waits until nothing runs, up to the cap, and says so;
                // it cut a build in a terminal or a Pi turn without a word.
                let since = Instant::now();
                let mut told = false;
                loop {
                    let agents = handle.update(cx, |_, _, cx| busy_agents(cx)).unwrap_or(0);
                    let mut busy = cx.background_executor().spawn(async { busy_terminals() }).await;
                    if agents > 0 {
                        busy.push(format!("{agents} agent turn(s) running"));
                    }
                    if busy.is_empty() {
                        if told {
                            report("nothing runs here any more: relaunching", false);
                        }
                        break;
                    }
                    let cap = relaunch_cap();
                    if since.elapsed() >= cap {
                        report(&format!("relaunching anyway after {} s: {}", cap.as_secs(), busy.join(", ")), true);
                        break;
                    }
                    if !told {
                        told = true;
                        report(
                            &format!(
                                "relaunch pending (new base) until nothing runs here, at most {} min: {}",
                                cap.as_secs() / 60,
                                busy.join(", ")
                            ),
                            true,
                        );
                    }
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                }
                let _ = handle.update(cx, |_, _, cx| {
                    if let Some(unmount) = current.unmount {
                        unmount(cx);
                    }
                });
                report(&format!("pid {} relaunching: exec {}", std::process::id(), exe.display()), false);
                let mut cmd = std::process::Command::new(&exe);
                if let Some(ld) = lib_path() {
                    cmd.env("LD_LIBRARY_PATH", ld);
                }
                if let Some(dist) = hot_deps::gentle_keep::process::get::<PathBuf>("hot-dist") {
                    cmd.env("GSG_HOT_DIST", dist);
                }
                let err = cmd.env("GSG_HOT_RELAUNCH", "1").args(std::env::args_os().skip(1)).exec();
                report(&format!("exec failed, keeping the old app: {err}"), true);
                // The unmount above saved the layout and let go of the
                // launch requests: mount the same build again, as a reload
                // (its terminals and agents park and come back).
                let _ = handle.update(cx, |_, window, cx| ui_mode(|| {
                    hot_deps::gentle_keep::set_reloading(true);
                    swap_root(window, cx);
                }));
                let _ = handle.update(cx, |_, window, cx| {
                    hot_deps::gentle_keep::set_reloading(false);
                    mount_ui(&current, window, cx);
                    window.refresh();
                });
                hot_deps::gentle_keep::set_reloading(false);
            }
        })
        .detach();
    }
}
