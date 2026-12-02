//! zanagsu: the fixed base of the real app's hot mode (copy of crates/hot
//! hot-base). Owns the Application and the window; mounts the app from
//! `libgentle_shell_gpui.so` (`gentle_hot_mount` replaces the window's root)
//! and, when that file changes, loads the new build into the SAME window.
//! Old builds are never unloaded.
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use hot_deps::gpui_kit::*;
use hot_deps::libloading;

type Mount = fn(&mut Window, &mut App) -> AnyView;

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

/// Copies the .so to a fresh name (dlopen caches by path) and loads it.
fn load(libs: &mut Vec<libloading::Library>) -> Result<Mount, String> {
    let src = app_path();
    let dst = std::env::temp_dir().join(format!("hot-app-{}-{}.so", std::process::id(), libs.len() + 1));
    std::fs::copy(&src, &dst).map_err(|e| format!("copy {}: {e}", src.display()))?;
    let lib = unsafe { libloading::Library::new(&dst) }.map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&dst);
    let mount: Mount = *unsafe { lib.get::<Mount>(b"gentle_hot_mount\0") }.map_err(|e| e.to_string())?;
    libs.push(lib);
    Ok(mount)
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
    let mut libs = Vec::new();
    let mount = load(&mut libs).unwrap_or_else(|e| panic!("hot-app-base: first load: {e}"));
    eprintln!("hot-app-base: pid {} loaded build 1", std::process::id());
    let assets = assets(&libs[0]);
    application().with_assets(assets).run(move |cx: &mut App| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(1280.), px(820.)), cx)),
            app_id: Some("dev.gentle-shell.gpui.hot".into()),
            titlebar: Some(TitlebarOptions { title: Some("Gentle Shell (hot)".into()), ..Default::default() }),
            ..Default::default()
        };
        let handle: AnyWindowHandle = cx.open_window(options, |_, cx| cx.new(|_| Placeholder)).unwrap().into();
        let _ = handle.update(cx, |_, window, cx| { mount(window, cx); });
        cx.activate(true);
        let path = app_path();
        cx.spawn(async move |cx| {
            let mut seen = mtime(&path);
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if mtime(&path) == seen {
                    continue;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
                seen = mtime(&path);
                let mount = match load(&mut libs) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("hot-app-base: reload failed, keeping the old app: {e}");
                        continue;
                    }
                };
                let n = libs.len();
                let r = handle.update(cx, |_, window, cx| {
                    mount(window, cx);
                    window.refresh();
                });
                eprintln!("hot-app-base: pid {} reloaded build {n} in the same window ({:?})", std::process::id(), r.is_ok());
            }
        })
        .detach();
    });
}
