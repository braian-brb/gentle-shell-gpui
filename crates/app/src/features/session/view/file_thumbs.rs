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

use gpui_kit::component::h_flex;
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

/// The video, PDF (and, with `images`, image) files a text names by path, as
/// this computer reads them (`resolve`), in order and without repeats, at most
/// `MAX_MEDIA`. A token counts when it ends in such an extension and is a
/// `~/`, absolute or folder-qualified path (shown even when the file is gone,
/// as a missing chip) or a bare name of a file that exists under `cwd`. A path
/// with spaces counts when it is quoted (`"…"`, `'…'`, `` `…` ``) and starts
/// like a path (`/`, `~/`, `./`, `../`) or names an existing file under `cwd`,
/// or when each space is escaped (`a\ b.mp4`); a quote around prose does not.
pub(super) fn media_in(text: &str, cwd: &Path, images: bool) -> Vec<PathBuf> {
    media_in_parts(&[text], cwd, images)
}

/// [`media_in`] over `parts` joined by newlines, remembered by their hash:
/// the views call it on every frame, and the scan (with an `is_file` per
/// bare name) runs once per text, not once per frame. A text that changes
/// (a streaming answer) is scanned again; the memo is dropped whole when it
/// grows past `MEMO_MAX` texts.
pub(super) fn media_in_parts(parts: &[&str], cwd: &Path, images: bool) -> Vec<PathBuf> {
    const MEMO_MAX: usize = 2048;
    thread_local! {
        static MEMO: std::cell::RefCell<std::collections::HashMap<u64, Vec<PathBuf>>> =
            Default::default();
    }
    // perf3 72: most texts name no media at all; they skip the hash (the
    // whole text per frame) and the memo.
    if !parts.iter().any(|part| may_name_media(part)) {
        return Vec::new();
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    cwd.hash(&mut hasher);
    images.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(found) = MEMO.with(|memo| memo.borrow().get(&key).cloned()) {
        return found;
    }
    let found = scan_media(&parts.join("\n"), cwd, images);
    MEMO.with(|memo| {
        let mut memo = memo.borrow_mut();
        if memo.len() >= MEMO_MAX {
            memo.clear();
        }
        memo.insert(key, found.clone());
    });
    found
}

/// Whether `text` has a `.` followed by a media extension ([`FileKind`]'s,
/// any case): without one, [`scan_media`] finds nothing.
fn may_name_media(text: &str) -> bool {
    const EXTENSIONS: [&[u8]; 12] = [
        b"png", b"jpg", b"jpeg", b"webp", b"gif", b"mp4", b"mov", b"webm", b"mkv", b"avi", b"m4v",
        b"pdf",
    ];
    let bytes = text.as_bytes();
    bytes.iter().enumerate().any(|(at, &b)| {
        b == b'.'
            && EXTENSIONS.iter().any(|ext| {
                bytes
                    .get(at + 1..at + 1 + ext.len())
                    .is_some_and(|after| after.eq_ignore_ascii_case(ext))
            })
    })
}

fn scan_media(text: &str, cwd: &Path, images: bool) -> Vec<PathBuf> {
    const MAX_MEDIA: usize = 6;
    let mut found: Vec<PathBuf> = Vec::new();
    let separators = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | '{' | '}' | ',' | ';' | '|'
            )
    };
    let add = |found: &mut Vec<PathBuf>, token: &str, quoted: bool| -> bool {
        let token = token.strip_prefix("file://").unwrap_or(token);
        let token = token.trim_end_matches(['.', ':', '!', '?', '*']);
        if token.is_empty() || token.contains("://") {
            return false;
        }
        let path = Path::new(token);
        let wanted = match FileKind::of(path) {
            FileKind::Video | FileKind::Pdf => true,
            FileKind::Image => images,
            FileKind::Other => false,
        };
        if !wanted {
            return false;
        }
        let resolved = resolve(token, cwd);
        if quoted && token.contains(char::is_whitespace) {
            let pathlike = ["/", "~/", "./", "../"]
                .iter()
                .any(|p| token.starts_with(p));
            if !pathlike && !resolved.is_file() {
                return false;
            }
        } else if !token.contains('/') && !resolved.is_file() {
            return false;
        }
        if !found.contains(&resolved) {
            found.push(resolved);
        }
        true
    };
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut token = String::new();
    while i < chars.len() && found.len() < MAX_MEDIA {
        let c = chars[i];
        if matches!(c, '"' | '\'' | '`')
            && token.is_empty()
            && let Some(len) = chars[i + 1..]
                .iter()
                .take(400)
                .take_while(|c| **c != '\n')
                .position(|x| *x == c)
        {
            let inner: String = chars[i + 1..i + 1 + len].iter().collect();
            if add(&mut found, inner.trim(), true) {
                i += len + 2;
                continue;
            }
        }
        if c == '\\' && chars.get(i + 1) == Some(&' ') {
            token.push(' ');
            i += 2;
            continue;
        }
        if separators(c) {
            if !token.is_empty() {
                add(&mut found, &std::mem::take(&mut token), false);
            }
        } else {
            token.push(c);
        }
        i += 1;
    }
    if !token.is_empty() && found.len() < MAX_MEDIA {
        add(&mut found, &token, false);
    }
    found
}

/// Tiles for `paths` (see [`media_in`]), each opening its file.
pub(super) fn tiles<'a>(
    id: &'a str,
    paths: &'a [PathBuf],
    view: Option<WeakEntity<SessionView>>,
) -> impl Iterator<Item = Stateful<Div>> + 'a {
    paths.iter().enumerate().map(move |(n, file)| {
        let id = format!("{id}-{n}");
        let (_, name) = crate::shared::ui::split_path(file);
        let tile = super::file_tile(
            id.clone(),
            &name,
            file.display().to_string().into(),
            super::FileStrip::Bubble,
            Some(file),
        );
        open_on_click(tile, file.clone(), view.clone()).debug_selector(move || id.clone())
    })
}

/// [`tiles`] in a wrapping row.
pub(super) fn row(id: &str, paths: &[PathBuf], view: Option<WeakEntity<SessionView>>) -> Div {
    h_flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(tiles(id, paths, view))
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
    fn media_in_finds_video_and_pdf_paths() {
        let cwd = Path::new("/work");
        let text = "mirá `~/v/clip.mp4`, (docs/a.pdf) y https://x.com/y.mp4 /abs/Z.PDF. otra /abs/Z.PDF; plain.pdf pic.png ./b/s.png";
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            media_in(text, cwd, false),
            vec![
                home.join("v/clip.mp4"),
                PathBuf::from("/work/docs/a.pdf"),
                PathBuf::from("/abs/Z.PDF"),
            ]
        );
        assert_eq!(media_in(text, cwd, true).len(), 4);
    }

    #[::core::prelude::v1::test]
    fn media_in_paths_with_spaces() {
        let cwd = Path::new("/work");
        let text = "uno \"/a b/Mi clip.mp4\", dos '~/x y/doc 1.pdf' tres `./v/a b.mkv` \
                    cuatro /q/e\\ s\\ c.mp4 y dijo \"mirá el video /z/solo.mp4\" ok";
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            media_in(text, cwd, false),
            vec![
                PathBuf::from("/a b/Mi clip.mp4"),
                home.join("x y/doc 1.pdf"),
                PathBuf::from("/work/./v/a b.mkv"),
                PathBuf::from("/q/e s c.mp4"),
                PathBuf::from("/z/solo.mp4"),
            ]
        );
        assert!(media_in("dijo \"ver mi clip.mp4 ahora\" y 'no es' prose.", cwd, true).is_empty());
        assert!(media_in("\"mirá clip final.mp4\"", cwd, false).is_empty());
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
