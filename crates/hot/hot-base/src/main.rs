//! The fixed base: owns the Application and the window, and mounts the root
//! view from `libhot_ui.so`. When that file changes on disk it loads the new
//! build and swaps the view in the SAME window (no close, no relaunch).
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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

fn ui_path() -> PathBuf {
    std::env::var_os("HOT_UI_LIB").map(PathBuf::from).unwrap_or_else(|| {
        let exe = std::env::current_exe().unwrap();
        exe.with_file_name("libhot_ui.so")
    })
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Copies the .so to a fresh name (dlopen caches by path) and loads it.
fn load(loaded: &mut Loaded) -> Result<Mount, String> {
    let src = ui_path();
    loaded.count += 1;
    let dst = std::env::temp_dir().join(format!("hot-ui-{}-{}.so", std::process::id(), loaded.count));
    std::fs::copy(&src, &dst).map_err(|e| format!("copy {}: {e}", src.display()))?;
    let lib = unsafe { libloading::Library::new(&dst) }.map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&dst);
    let mount: Mount = *unsafe { lib.get::<Mount>(b"hot_ui_mount\0") }.map_err(|e| e.to_string())?;
    loaded.libs.push(lib);
    Ok(mount)
}

fn main() {
    let mut loaded = Loaded { libs: Vec::new(), count: 0 };
    let mount = load(&mut loaded).unwrap_or_else(|e| panic!("hot-base: first load: {e}"));
    eprintln!("hot-base: pid {} loaded build 1", std::process::id());
    hot_gpui::gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(800.), px(500.)), cx);
        let handle: WindowHandle<Shell> = cx
            .open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                |window, cx| {
                    let child = mount(window, cx);
                    cx.new(|_| Shell { child })
                },
            )
            .unwrap();
        cx.activate(true);
        let path = ui_path();
        cx.spawn(async move |cx| {
            let mut seen = mtime(&path);
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let now = mtime(&path);
                if now == seen {
                    continue;
                }
                // Let the linker finish writing before loading.
                cx.background_executor().timer(Duration::from_millis(300)).await;
                seen = mtime(&path);
                let mount = match load(&mut loaded) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("hot-base: reload failed, keeping the old UI: {e}");
                        continue;
                    }
                };
                let n = loaded.count;
                let _ = handle.update(cx, |shell, window, cx| {
                    shell.child = mount(window, cx);
                    cx.notify();
                });
                if std::env::var_os("HOT_DLCLOSE").is_some() && loaded.libs.len() > 1 {
                    let old = loaded.libs.remove(0);
                    eprintln!("hot-base: dlclose of the previous build: {:?}", old.close());
                }
                eprintln!("hot-base: pid {} reloaded build {n} in the same window", std::process::id());
            }
        })
        .detach();
    });
}
