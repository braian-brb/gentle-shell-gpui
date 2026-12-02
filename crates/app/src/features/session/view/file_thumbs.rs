//! zanagsu: file tiles that look like the ones in Claude Code inside zterm.
//! A video, a PDF or an image attached as a path shows a thumbnail in its
//! tile (made off the interface thread with `ffmpegthumbnailer` / `pdftoppm`
//! and kept under `~/.cache/gentle-shell/thumbs/`, keyed by path, mtime and
//! size), and a click opens the file: an image in the in-app preview, the
//! rest with `pi-image-view` (mpv for videos) or `xdg-open`.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use gpui_kit::*;

use crate::features::session::SessionView;

/// What a file tile shows for its file, by extension.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FileKind {
    Image,
    Video,
    Pdf,
    Other,
}

impl FileKind {
    pub(super) fn of(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());
        match ext.as_deref() {
            Some("png" | "jpg" | "jpeg" | "webp" | "gif") => Self::Image,
            Some("mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v") => Self::Video,
            Some("pdf") => Self::Pdf,
            _ => Self::Other,
        }
    }
}

/// A path from a sent message's `Attached files:` block as this computer
/// reads it: `~/` expanded and a relative one under the agent's folder.
pub(super) fn resolve(path: &str, cwd: &Path) -> PathBuf {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// The tile's thumbnail for `path`, or `None` for a kind that has none. It
/// loads in the background; until then (or when it can't be made) the image
/// element shows its fallback.
pub(super) fn thumb_source(path: &Path, kind: FileKind) -> Option<ImageSource> {
    let path = path.to_path_buf();
    match kind {
        FileKind::Other => None,
        FileKind::Image => Some(ImageSource::Resource(Resource::Path(Arc::from(path)))),
        FileKind::Video | FileKind::Pdf => Some(ImageSource::Custom(Arc::new(
            move |window, cx| match window.use_asset::<FileThumb>(&path, cx)? {
                Some(png) => window.use_asset::<ImgResourceLoader>(&Resource::Path(png), cx),
                None => Some(Err(ImageCacheError::Asset("no thumbnail".into()))),
            },
        ))),
    }
}

/// The thumbnail PNG made for a video or PDF, or `None` when the tool is
/// missing, fails or the file is gone.
enum FileThumb {}

impl Asset for FileThumb {
    type Source = PathBuf;
    type Output = Option<Arc<Path>>;

    fn load(source: PathBuf, _cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        async move { make_thumb(&source).map(Arc::from) }
    }
}

fn make_thumb(source: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(source).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    meta.modified().ok().hash(&mut hasher);
    let dir = dirs::cache_dir()?.join("gentle-shell").join("thumbs");
    let out = dir.join(format!("{:016x}.png", hasher.finish()));
    if out.is_file() {
        return Some(out);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let ok = match FileKind::of(source) {
        FileKind::Video => Command::new("ffmpegthumbnailer")
            .arg("-i")
            .arg(source)
            .arg("-o")
            .arg(&out)
            .args(["-s", "256"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success()),
        FileKind::Pdf => Command::new("pdftoppm")
            .args([
                "-png",
                "-f",
                "1",
                "-l",
                "1",
                "-scale-to",
                "256",
                "-singlefile",
            ])
            .arg(source)
            .arg(out.with_extension(""))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success()),
        _ => false,
    };
    (ok && out.is_file()).then_some(out)
}

/// Opens `path` outside the app, detached: a video or image with
/// `pi-image-view` when it's there (mpv for a video), anything else (or
/// without it) with `xdg-open`.
pub(super) fn open_external(path: &Path) {
    let viewer = dirs::home_dir()
        .map(|home| home.join("Dev/zanagsu.dots/extensions/bin/pi-image-view"))
        .filter(|viewer| viewer.is_file());
    let program = match (FileKind::of(path), viewer) {
        (FileKind::Video | FileKind::Image, Some(viewer)) => viewer,
        _ => PathBuf::from("xdg-open"),
    };
    let child = Command::new(program)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    // Reaped off the interface thread so it doesn't stay a zombie.
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

/// `tile`, opening `path` when clicked: an image in `view`'s preview (when
/// there is one), anything else outside the app.
pub(super) fn open_on_click(
    tile: Stateful<Div>,
    path: PathBuf,
    view: Option<WeakEntity<SessionView>>,
) -> Stateful<Div> {
    tile.cursor_pointer().on_click(move |_, _, cx| {
        cx.stop_propagation();
        let in_app = FileKind::of(&path) == FileKind::Image && path.is_file();
        match view.as_ref().filter(|_| in_app) {
            Some(view) => {
                let source = ImageSource::Resource(Resource::Path(Arc::from(path.clone())));
                view.update(cx, |this, cx| this.open_image(source, cx)).ok();
            }
            None => open_external(&path),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn file_kind_by_extension() {
        assert_eq!(FileKind::of(Path::new("/a/Clip 1.MP4")), FileKind::Video);
        assert_eq!(FileKind::of(Path::new("doc.pdf")), FileKind::Pdf);
        assert_eq!(FileKind::of(Path::new("ñandú.jpeg")), FileKind::Image);
        assert_eq!(FileKind::of(Path::new("notes")), FileKind::Other);
    }

    #[::core::prelude::v1::test]
    fn resolve_relative_and_home_paths() {
        let cwd = Path::new("/work");
        assert_eq!(
            resolve("src/a b.rs", cwd),
            PathBuf::from("/work/src/a b.rs")
        );
        assert_eq!(resolve("/abs/x.pdf", cwd), PathBuf::from("/abs/x.pdf"));
        let home = dirs::home_dir().unwrap();
        assert_eq!(resolve("~/x.pdf", cwd), home.join("x.pdf"));
    }
}
