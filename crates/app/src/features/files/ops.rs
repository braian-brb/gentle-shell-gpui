//! The file operations behind the tree's context menu. The path helpers are
//! pure; the rest is blocking I/O: call off the UI thread.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use gpui_kit::App;

use crate::shared::language;

/// What a paste does with the clipboard entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipMode {
    Copy,
    Cut,
}

/// The text these messages are made of: they carry a name or a path, and the
/// jobs run off the UI thread, where there is no `&App` to read the interface
/// language from. The tree builds these words before handing the job over.
pub struct Words {
    name_required: String,
    not_valid_name: String,
    cant_paste: String,
    into_itself: String,
    already_exists_in: String,
    already_exists: String,
}

impl Words {
    pub fn read(cx: &App) -> Self {
        Self {
            name_required: language::text(cx, "files.ops.name_required"),
            not_valid_name: language::text(cx, "files.ops.not_valid_name"),
            cant_paste: language::text(cx, "files.ops.cant_paste"),
            into_itself: language::text(cx, "files.ops.into_itself"),
            already_exists_in: language::text(cx, "files.ops.already_exists_in"),
            already_exists: language::text(cx, "files.ops.already_exists"),
        }
    }
}

/// `path` relative to `root` with `/` separators: `.` for the root itself,
/// the full path for anything outside it.
pub fn relative_path(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".into(),
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.display().to_string(),
    }
}

/// The folder a paste on `target` lands in: the folder itself, or a file's
/// parent. A folder pasted onto itself lands beside itself.
pub fn paste_dir(target: &Path, target_is_dir: bool, source: &Path) -> PathBuf {
    if target_is_dir && target != source {
        target.to_path_buf()
    } else {
        target.parent().unwrap_or(target).to_path_buf()
    }
}

/// `name copy.ext`, then `name copy 2.ext`, … beside `path`: the first name
/// `exists` reports free. Folders and dotfiles (`.env`) keep their whole name
/// as the stem.
pub fn copy_name(path: &Path, is_dir: bool, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let parent = path.parent().unwrap_or(Path::new(""));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 => name.split_at(dot),
        _ => (name.as_str(), ""),
    };
    (1u32..)
        .map(|n| match n {
            1 => parent.join(format!("{stem} copy{ext}")),
            n => parent.join(format!("{stem} copy {n}{ext}")),
        })
        .find(|candidate| !exists(candidate))
        .expect("an unused copy name")
}

/// Where pasting `source` into `dir` puts it. A copy never overwrites: a
/// taken name (pasting beside the original included) gets a ` copy` suffix.
/// A move refuses a taken name and a folder moving into itself; moving to
/// where it already is gives `Ok(None)`.
pub fn paste_destination(
    source: &Path,
    source_is_dir: bool,
    dir: &Path,
    mode: ClipMode,
    words: &Words,
    exists: impl Fn(&Path) -> bool,
) -> Result<Option<PathBuf>, String> {
    let name = source
        .file_name()
        .ok_or_else(|| format!("{} {}", words.cant_paste, source.display()))?;
    let shown = name.to_string_lossy();
    let dest = dir.join(name);
    if source_is_dir && dir.starts_with(source) {
        return Err(format!(
            "{} “{shown}” {}",
            words.cant_paste, words.into_itself
        ));
    }
    match mode {
        ClipMode::Cut if dest == source => Ok(None),
        ClipMode::Cut if exists(&dest) => Err(format!(
            "“{shown}” {} {}",
            words.already_exists_in,
            dir.file_name()
                .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into())
        )),
        ClipMode::Cut => Ok(Some(dest)),
        ClipMode::Copy if exists(&dest) => Ok(Some(copy_name(&dest, source_is_dir, exists))),
        ClipMode::Copy => Ok(Some(dest)),
    }
}

/// `name` as a new single entry beside others: not empty, not `.`/`..`, no
/// separators.
pub fn check_name<'a>(name: &'a str, words: &Words) -> Result<&'a str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(words.name_required.clone());
    }
    if name == "." || name == ".." || name.contains('/') || name.contains(std::path::MAIN_SEPARATOR)
    {
        return Err(format!("“{name}” {}", words.not_valid_name));
    }
    Ok(name)
}

/// A new entry typed into `dir`: `a/b/c.rs` creates the folders on the way.
pub fn new_entry_path(dir: &Path, typed: &str, words: &Words) -> Result<PathBuf, String> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() {
        return Err(words.name_required.clone());
    }
    let rel = Path::new(typed);
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("“{typed}” {}", words.not_valid_name));
    }
    Ok(dir.join(rel))
}

/// A new empty file or folder; never replaces an existing entry.
pub fn create(path: &Path, is_dir: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if is_dir {
        fs::create_dir(path)
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(drop)
    }
}

/// Rename in place, refusing to replace another entry. A case-only rename on
/// a case-insensitive disk is allowed: both names are the same entry.
pub fn rename(from: &Path, to: &Path, words: &Words) -> io::Result<()> {
    if to != from && fs::symlink_metadata(to).is_ok() && !same_entry(from, to) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            words.already_exists.clone(),
        ));
    }
    fs::rename(from, to)
}

/// Move `from` to `to` (which must not exist), copying across disks.
pub fn move_entry(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_all(from, to)?;
            remove_all(from)
        }
        other => other,
    }
}

/// Copy a file, or a folder with everything in it, to `to`. Symlinks are
/// copied as links on Unix.
pub fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    #[cfg(unix)]
    if meta.file_type().is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(from)?, to);
    }
    if meta.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to).map(drop)
    }
}

fn remove_all(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(unix)]
fn same_entry(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_entry(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn taken(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |p| set.contains(p)
    }

    /// The words in English, as the catalog gives them.
    fn words() -> Words {
        Words {
            name_required: "A name is required".into(),
            not_valid_name: "is not a valid name".into(),
            cant_paste: "Can't paste".into(),
            into_itself: "into itself".into(),
            already_exists_in: "already exists in".into(),
            already_exists: "an entry with that name already exists".into(),
        }
    }

    #[test]
    fn messages_carry_the_name_or_path_they_are_about() {
        let words = words();
        assert_eq!(
            check_name("a/b", &words).unwrap_err(),
            "“a/b” is not a valid name"
        );
        assert_eq!(check_name("  ", &words).unwrap_err(), "A name is required");
        assert_eq!(
            new_entry_path(Path::new("/r"), " ", &words).unwrap_err(),
            "A name is required"
        );
        assert_eq!(
            paste_destination(
                Path::new("/r/src"),
                true,
                Path::new("/r/src/deep"),
                ClipMode::Copy,
                &words,
                taken(&[])
            )
            .unwrap_err(),
            "Can't paste “src” into itself"
        );
        assert_eq!(
            paste_destination(
                Path::new("/r/a.rs"),
                false,
                Path::new("/r/src"),
                ClipMode::Cut,
                &words,
                taken(&["/r/src/a.rs"])
            )
            .unwrap_err(),
            "“a.rs” already exists in src"
        );
    }

    #[test]
    fn copy_names_count_up_past_taken_ones() {
        let none = taken(&[]);
        assert_eq!(
            copy_name(Path::new("/p/main.rs"), false, &none),
            PathBuf::from("/p/main copy.rs")
        );
        assert_eq!(
            copy_name(Path::new("/p/a.tar.gz"), false, &none),
            PathBuf::from("/p/a.tar copy.gz")
        );
        assert_eq!(
            copy_name(Path::new("/p/.env"), false, &none),
            PathBuf::from("/p/.env copy")
        );
        assert_eq!(
            copy_name(Path::new("/p/v1.2"), true, &none),
            PathBuf::from("/p/v1.2 copy")
        );
        let some = taken(&["/p/main copy.rs", "/p/main copy 2.rs"]);
        assert_eq!(
            copy_name(Path::new("/p/main.rs"), false, some),
            PathBuf::from("/p/main copy 3.rs")
        );
    }

    #[test]
    fn relative_paths_use_slashes_and_fall_back_to_absolute() {
        let root = Path::new("/repo");
        assert_eq!(relative_path(root, Path::new("/repo")), ".");
        assert_eq!(
            relative_path(root, Path::new("/repo/src/main.rs")),
            "src/main.rs"
        );
        assert_eq!(
            relative_path(root, Path::new("/elsewhere/x")),
            "/elsewhere/x"
        );
        // A sibling sharing the prefix is not inside.
        assert_eq!(
            relative_path(root, Path::new("/repository/x")),
            "/repository/x"
        );
    }

    #[test]
    fn pastes_land_in_the_folder_or_the_files_parent() {
        let elsewhere = Path::new("/x/y");
        assert_eq!(
            paste_dir(Path::new("/r/src"), true, elsewhere),
            PathBuf::from("/r/src")
        );
        assert_eq!(
            paste_dir(Path::new("/r/src/a.rs"), false, elsewhere),
            PathBuf::from("/r/src")
        );
        assert_eq!(
            paste_dir(Path::new("/r/src"), true, Path::new("/r/src")),
            PathBuf::from("/r")
        );

        let free = taken(&[]);
        assert_eq!(
            paste_destination(
                Path::new("/r/a.rs"),
                false,
                Path::new("/r/src"),
                ClipMode::Cut,
                &words(),
                &free
            ),
            Ok(Some(PathBuf::from("/r/src/a.rs")))
        );
        // Moving onto itself does nothing; copying beside itself makes a copy.
        let original = taken(&["/r/a.rs"]);
        assert_eq!(
            paste_destination(
                Path::new("/r/a.rs"),
                false,
                Path::new("/r"),
                ClipMode::Cut,
                &words(),
                &original
            ),
            Ok(None)
        );
        assert_eq!(
            paste_destination(
                Path::new("/r/a.rs"),
                false,
                Path::new("/r"),
                ClipMode::Copy,
                &words(),
                &original
            ),
            Ok(Some(PathBuf::from("/r/a copy.rs")))
        );
        // A move never replaces an entry.
        let clash = taken(&["/r/src/a.rs"]);
        assert!(
            paste_destination(
                Path::new("/r/a.rs"),
                false,
                Path::new("/r/src"),
                ClipMode::Cut,
                &words(),
                clash
            )
            .is_err()
        );
    }

    #[test]
    fn folders_cannot_be_pasted_into_their_own_subtree() {
        let free = taken(&[]);
        for mode in [ClipMode::Cut, ClipMode::Copy] {
            assert!(
                paste_destination(
                    Path::new("/r/src"),
                    true,
                    Path::new("/r/src/deep"),
                    mode,
                    &words(),
                    &free
                )
                .is_err()
            );
            assert!(
                paste_destination(
                    Path::new("/r/src"),
                    true,
                    Path::new("/r/src"),
                    mode,
                    &words(),
                    &free
                )
                .is_err()
            );
        }
        // `/r/srcs` only shares a prefix.
        assert_eq!(
            paste_destination(
                Path::new("/r/src"),
                true,
                Path::new("/r/srcs"),
                ClipMode::Cut,
                &words(),
                &free
            ),
            Ok(Some(PathBuf::from("/r/srcs/src")))
        );
    }

    #[test]
    fn names_are_single_entries_and_new_paths_stay_inside() {
        let words = words();
        assert_eq!(check_name("  lib.rs ", &words), Ok("lib.rs"));
        assert!(check_name("", &words).is_err());
        assert!(check_name("..", &words).is_err());
        assert!(check_name("a/b", &words).is_err());
        assert_eq!(
            new_entry_path(Path::new("/r"), "a/b.rs", &words),
            Ok(PathBuf::from("/r/a/b.rs"))
        );
        assert_eq!(
            new_entry_path(Path::new("/r"), "dir/", &words),
            Ok(PathBuf::from("/r/dir"))
        );
        assert!(new_entry_path(Path::new("/r"), "../x", &words).is_err());
        assert!(new_entry_path(Path::new("/r"), "/etc/x", &words).is_err());
    }

    #[test]
    fn copies_folders_and_refuses_to_rename_over_entries() {
        let dir = std::env::temp_dir().join(format!("gentle-ops-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/inner")).unwrap();
        fs::write(dir.join("src/inner/a.rs"), "a").unwrap();
        fs::write(dir.join("b.rs"), "b").unwrap();

        copy_all(&dir.join("src"), &dir.join("src copy")).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("src copy/inner/a.rs")).unwrap(),
            "a"
        );

        assert_eq!(
            rename(&dir.join("b.rs"), &dir.join("src"), &words())
                .unwrap_err()
                .to_string(),
            "an entry with that name already exists"
        );
        rename(&dir.join("b.rs"), &dir.join("c.rs"), &words()).unwrap();
        assert!(dir.join("c.rs").is_file());

        create(&dir.join("new/deep.rs"), false).unwrap();
        assert!(create(&dir.join("new/deep.rs"), false).is_err());
        move_entry(&dir.join("new"), &dir.join("src/new")).unwrap();
        assert!(dir.join("src/new/deep.rs").is_file());
        fs::remove_dir_all(&dir).unwrap();
    }
}
