//! zanagsu: the fixed base of the real app's hot mode (copy of crates/hot
//! hot-base). Owns the Application and the window; mounts the app from
//! `libgentle_shell_gpui.so` (`gentle_hot_mount` replaces the window's root)
//! and, when that file changes, loads the new build into the SAME window.
//! Old builds are never unloaded.
use std::path::{Path, PathBuf};
use std::os::unix::process::CommandExt;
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

struct Placeholder;
impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn app_path() -> PathBuf {
    std::env::var_os("HOT_APP_LIB").map(PathBuf::from).unwrap_or_else(|| {
        std::env::current_exe().unwrap().with_file_name("libgentle_shell_gpui.so")
    })
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Copies the .so to a fresh name (dlopen caches by path), loads it and checks
/// its `HOT_UI_BASE_ID` before running any of its code. A failing dlopen (the
/// new build wants symbols of another libhot_deps.so) also means relaunch.
fn load(libs: &mut Vec<libloading::Library>) -> Result<Build, LoadErr> {
    let src = app_path();
    let dst = std::env::temp_dir().join(format!("hot-app-{}-{}.so", std::process::id(), libs.len() + 1));
    std::fs::copy(&src, &dst).map_err(|e| LoadErr::Copy(format!("copy {}: {e}", src.display())))?;
    let lib = unsafe { libloading::Library::new(&dst) }.map_err(|e| LoadErr::Open(e.to_string()));
    let _ = std::fs::remove_file(&dst);
    let lib = lib?;
    let id = unsafe { lib.get::<*const [u8; 16]>(b"HOT_UI_BASE_ID\0") }
        .map(|s| unsafe { **s })
        .map_err(|e| LoadErr::Open(e.to_string()))?;
    if id != hot_deps::base_id() {
        libs.push(lib); // never unloaded: its statics may already be in use
        return Err(LoadErr::OtherBase(String::from_utf8_lossy(&id).into_owned()));
    }
    let mount: Mount = *unsafe { lib.get::<Mount>(b"gentle_hot_mount\0") }.map_err(|e| LoadErr::Open(e.to_string()))?;
    let unmount = unsafe { lib.get::<Unmount>(b"gentle_hot_unmount\0") }.ok().map(|s| *s);
    libs.push(lib);
    Ok(Build { mount, unmount })
}

fn exe_base_id(exe: &Path) -> Option<String> {
    let out = std::process::Command::new(exe).arg("--base-id").output().ok()?;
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

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--base-id") {
        println!("{}", hot_deps::BASE_ID);
        return;
    }
    // The hot mount skips main's instance claim and profile: never let it
    // touch the daily app's data folder.
    if std::env::var_os("GENTLE_SHELL_GPUI_DATA_DIR").is_none() {
        eprintln!("hot-app-base: set GENTLE_SHELL_GPUI_DATA_DIR to a data folder of its own (never the daily app's)");
        std::process::exit(2);
    }
    // A relaunch (exec) inherits the old process's environment: this one is
    // not prepared yet (else gpui_kit::init is skipped and the theme is missing).
    // SAFETY: first thing in main, single-threaded.
    unsafe { std::env::remove_var("GENTLE_HOT_PREPARED") };
    // Before a rebuild replaces it (then /proc/self/exe says "(deleted)").
    let exe = std::env::current_exe().unwrap();
    let mut libs = Vec::new();
    let first = match load(&mut libs) {
        Ok(b) => b,
        Err(LoadErr::Copy(e) | LoadErr::Open(e)) => panic!("hot-app-base: first load: {e}"),
        Err(LoadErr::OtherBase(id)) => panic!(
            "hot-app-base: first load: the app is for base {id}, this is {} (run zanagsu/hot-app.sh)",
            hot_deps::BASE_ID
        ),
    };
    eprintln!("hot-app-base: pid {} base {} loaded build 1", std::process::id(), hot_deps::BASE_ID);
    let assets = assets(&libs[0]);
    application().with_assets(assets).run(move |cx: &mut App| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(1280.), px(820.)), cx)),
            app_id: Some("dev.gentle-shell.gpui.hot".into()),
            titlebar: Some(TitlebarOptions { title: Some("Gentle Shell (hot)".into()), ..Default::default() }),
            ..Default::default()
        };
        let handle: AnyWindowHandle = cx.open_window(options, |_, cx| cx.new(|_| Placeholder)).unwrap().into();
        let _ = handle.update(cx, |_, window, cx| { (first.mount)(window, cx); });
        cx.activate(true);
        let path = app_path();
        cx.spawn(async move |cx| {
            let mut seen = mtime(&path);
            let mut current = first;
            let tick = Duration::from_millis(300);
            loop {
                cx.background_executor().timer(tick).await;
                if mtime(&path) == seen {
                    continue;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
                seen = mtime(&path);
                let (reason, want) = match load(&mut libs) {
                    Ok(next) => {
                        let n = libs.len();
                        // 1. The old build saves its layout; 2. its root goes
                        // with `reloading` on, so its terminals and agents park
                        // (this update's end releases the entities); 3. the new
                        // build mounts and takes them back; 4. the new build
                        // ends what no pane of its layout will take (gentle_keep::retain).
                        let r = handle.update(cx, |_, window, cx| {
                            if let Some(unmount) = current.unmount {
                                unmount(cx);
                            }
                            hot_deps::gentle_keep::set_reloading(true);
                            window.replace_root(cx, |_, _| Placeholder);
                            window.refresh();
                        });
                        // The last frame drawn still holds the shown views: one
                        // frame of the placeholder releases them (and they park).
                        cx.background_executor().timer(Duration::from_millis(200)).await;
                        let r = r.and_then(|_| {
                            handle.update(cx, |_, window, cx| {
                                hot_deps::gentle_keep::set_reloading(false);
                                (next.mount)(window, cx);
                                window.refresh();
                            })
                        });
                        hot_deps::gentle_keep::set_reloading(false);
                        current = next;
                        eprintln!("hot-app-base: pid {} reloaded build {n} in the same window ({:?})", std::process::id(), r.is_ok());
                        continue;
                    }
                    Err(LoadErr::Copy(e)) => {
                        eprintln!("hot-app-base: reload failed, keeping the old app: {e}");
                        continue;
                    }
                    Err(LoadErr::OtherBase(id)) => {
                        (format!("the new app is for base {id}, this is {}", hot_deps::BASE_ID), Some(id))
                    }
                    Err(LoadErr::Open(e)) => (format!("dlopen of the new app failed: {e}"), None),
                };
                // Relaunch: wait (up to 10 min) for a base binary with the new
                // fingerprint, then exec it (same pid, a new window).
                eprintln!("hot-app-base: {reason}; waiting for the new hot-app-base to relaunch");
                let start = Instant::now();
                loop {
                    let id = exe_base_id(&exe);
                    let ready = match (&want, &id) {
                        (Some(w), Some(id)) => w == id,
                        (None, Some(id)) => id != hot_deps::BASE_ID,
                        _ => false,
                    };
                    if ready {
                        break;
                    }
                    if start.elapsed() > Duration::from_secs(600) {
                        eprintln!("hot-app-base: no new base after 10 min, keeping the old app");
                        break;
                    }
                    cx.background_executor().timer(tick).await;
                }
                if start.elapsed() > Duration::from_secs(600) {
                    continue;
                }
                let _ = handle.update(cx, |_, _, cx| {
                    if let Some(unmount) = current.unmount {
                        unmount(cx);
                    }
                });
                eprintln!("hot-app-base: pid {} relaunching: exec {}", std::process::id(), exe.display());
                let err = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).exec();
                eprintln!("hot-app-base: exec failed, keeping the old app: {err}");
            }
        })
        .detach();
    });
}
