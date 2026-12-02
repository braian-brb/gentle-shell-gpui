//! The fixed base: owns the Application and the window, and mounts the root
//! view from `libhot_ui.so`. When that file changes on disk it loads the new
//! build and swaps the view in the SAME window (no close, no relaunch).
//!
//! Only a build with the base's own fingerprint (`hot_gpui::BASE_ID`, read
//! from the `HOT_UI_BASE_ID` static before any code of the `.so` runs) is
//! mounted. Another fingerprint, or a dlopen that fails (symbols of another
//! `libhot_gpui.so` that do not resolve), relaunches the whole base: it waits
//! for the new `hot-base` binary (`--base-id`) and `exec`s it.
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use hot_gpui::gpui;
use hot_gpui::gpui::{
    AnyView, App, AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled,
    Window, WindowBounds, WindowHandle, WindowOptions, div, px, size,
};

type Mount = fn(&mut Window, &mut App) -> AnyView;

struct Shell {
    child: AnyView,
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.child.clone())
    }
}

/// Keeps every loaded build: the old view's code must outlive it (no dlclose
/// unless HOT_DLCLOSE=1, the experiment for the report).
struct Loaded {
    libs: Vec<libloading::Library>,
    count: usize,
}

/// Why a build cannot be mounted in place.
enum LoadErr {
    /// The file could not be copied (still being written): try again later.
    Copy(String),
    /// dlopen or a symbol failed: the base under the UI changed.
    Open(String),
    /// Built for another base (its fingerprint).
    OtherBase(String),
}

fn ui_path() -> PathBuf {
    std::env::var_os("HOT_UI_LIB").map(PathBuf::from).unwrap_or_else(|| {
        let exe = std::env::current_exe().unwrap();
        exe.with_file_name("libhot_ui.so")
    })
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Copies the .so to a fresh name (dlopen caches by path) and loads it with
/// RTLD_NOW, so a symbol that does not resolve fails here and not mid-frame.
fn load(loaded: &mut Loaded) -> Result<Mount, LoadErr> {
    use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
    let src = ui_path();
    loaded.count += 1;
    let dst = std::env::temp_dir().join(format!("hot-ui-{}-{}.so", std::process::id(), loaded.count));
    std::fs::copy(&src, &dst).map_err(|e| LoadErr::Copy(format!("copy {}: {e}", src.display())))?;
    let lib = unsafe { Library::open(Some(&dst), RTLD_NOW | RTLD_LOCAL) };
    let _ = std::fs::remove_file(&dst);
    let lib: libloading::Library = lib.map_err(|e| LoadErr::Open(e.to_string()))?.into();
    let id = unsafe { lib.get::<*const [u8; 16]>(b"HOT_UI_BASE_ID\0") }
        .map(|s| unsafe { **s })
        .map_err(|e| LoadErr::Open(e.to_string()))?;
    if id != hot_gpui::base_id() {
        // Not unloaded: its init already ran against our libhot_gpui.so.
        loaded.libs.push(lib);
        return Err(LoadErr::OtherBase(String::from_utf8_lossy(&id).into_owned()));
    }
    let mount: Mount = *unsafe { lib.get::<Mount>(b"hot_ui_mount\0") }.map_err(|e| LoadErr::Open(e.to_string()))?;
    loaded.libs.push(lib);
    Ok(mount)
}

/// The fingerprint of the `hot-base` binary on disk now (`None` while it is
/// missing or half written).
fn exe_base_id(exe: &Path) -> Option<String> {
    let out = std::process::Command::new(exe).arg("--base-id").output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && id.len() == 16).then_some(id)
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--base-id") {
        println!("{}", hot_gpui::BASE_ID);
        return;
    }
    // Before a rebuild replaces it (then /proc/self/exe says "(deleted)").
    let exe = std::env::current_exe().unwrap();
    let mut loaded = Loaded { libs: Vec::new(), count: 0 };
    let mount = match load(&mut loaded) {
        Ok(m) => m,
        Err(LoadErr::Copy(e) | LoadErr::Open(e)) => panic!("hot-base: first load: {e}"),
        Err(LoadErr::OtherBase(id)) => {
            panic!("hot-base: first load: libhot_ui.so is for base {id}, this is {}", hot_gpui::BASE_ID)
        }
    };
    eprintln!("hot-base: pid {} base {} loaded build 1", std::process::id(), hot_gpui::BASE_ID);
    hot_gpui::gpui_platform::application().run(move |cx: &mut App| {
        // Hot mode: from here on every task spawned outside stable mode is a UI
        // task that dies at the next reset (gpui patched by zanagsu/hot-gpui.patch).
        gpui::hot::enable();
        gpui::hot::stable(|| run_stable(cx, exe, loaded, mount));
    });
}

/// Everything the base does is stable: window, file watcher, its own timer.
fn run_stable(cx: &mut App, exe: PathBuf, mut loaded: Loaded, mount: Mount) {
    {
        let bounds = Bounds::centered(None, size(px(800.), px(500.)), cx);
        let handle: WindowHandle<Shell> = cx
            .open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                |window, cx| {
                    let child = gpui::hot::ui(|| mount(window, cx));
                    cx.new(|_| Shell { child })
                },
            )
            .unwrap();
        cx.activate(true);
        // A stable task: must keep ticking across reloads.
        cx.spawn(async move |cx| {
            for n in 0.. {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                eprintln!("hot-base: stable tick {n}");
            }
        })
        .detach();
        let path = ui_path();
        cx.spawn(async move |cx| {
            let mut seen = mtime(&path);
            let tick = Duration::from_millis(300);
            loop {
                cx.background_executor().timer(tick).await;
                let now = mtime(&path);
                if now == seen {
                    continue;
                }
                // Let the linker finish writing before loading.
                cx.background_executor().timer(tick).await;
                if mtime(&path) != now {
                    continue;
                }
                seen = now;
                // What the new base binary must report before the exec.
                let (reason, want) = match load(&mut loaded) {
                    Ok(mount) => {
                        let n = loaded.count;
                        // Unmount: gpui forgets every task, callback, global and frame
                        // state of the old build. Then mount the new one in UI mode.
                        cx.update(|cx| cx.hot_reset());
                        let _ = handle.update(cx, |shell, window, cx| {
                            shell.child = gpui::hot::ui(|| mount(window, cx));
                            cx.notify();
                        });
                        if std::env::var_os("HOT_DLCLOSE").is_some() && loaded.libs.len() > 1 {
                            let old = loaded.libs.remove(0);
                            eprintln!("hot-base: dlclose of the previous build: {:?}", old.close());
                        }
                        eprintln!("hot-base: pid {} reloaded build {n} in the same window", std::process::id());
                        continue;
                    }
                    Err(LoadErr::Copy(e)) => {
                        eprintln!("hot-base: {e}; trying again");
                        seen = None;
                        continue;
                    }
                    Err(LoadErr::OtherBase(id)) => {
                        (format!("libhot_ui.so is for base {id}, this is {}", hot_gpui::BASE_ID), Some(id))
                    }
                    Err(LoadErr::Open(e)) => (format!("dlopen of the new libhot_ui.so failed: {e}"), None),
                };
                eprintln!("hot-base: relaunch needed: {reason}; waiting for the new {}", exe.display());
                let start = Instant::now();
                loop {
                    let id = exe_base_id(&exe);
                    let ready = match (&want, &id) {
                        (Some(w), Some(id)) => w == id,
                        (None, Some(id)) => id != hot_gpui::BASE_ID,
                        _ => false,
                    };
                    if ready {
                        break;
                    }
                    if start.elapsed() > Duration::from_secs(120) {
                        eprintln!("hot-base: no matching binary after 120 s (it says {id:?}); relaunching anyway");
                        break;
                    }
                    cx.background_executor().timer(tick).await;
                }
                eprintln!("hot-base: pid {} relaunching: exec {}", std::process::id(), exe.display());
                let err = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).exec();
                eprintln!("hot-base: exec failed, keeping the old UI: {err}");
            }
        })
        .detach();
    }
}
