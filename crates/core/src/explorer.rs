//! Pure rules for the folder explorer (oil.nvim style): which entries of a
//! directory show, in what order, for a filter, which folder a typed or
//! pasted absolute path names, and how a folder in a WSL distro reads.

use crate::backend::Backend;

/// One directory entry as the explorer lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

/// The entries to show for `filter`: folders first, then files, each by name
/// (case-insensitive) while nothing is typed, or by fuzzy score otherwise.
/// Dotfiles stay hidden unless the filter itself starts with a dot.
pub fn visible(entries: &[Entry], filter: &str) -> Vec<Entry> {
    let query = filter.trim().to_lowercase();
    let hidden = query.starts_with('.');
    let mut shown: Vec<(usize, String, &Entry)> = entries
        .iter()
        .filter(|e| hidden == e.name.starts_with('.'))
        .filter_map(|e| {
            Some((
                crate::fuzzy::fuzzy_score(&query, &e.name)?,
                e.name.to_lowercase(),
                e,
            ))
        })
        .collect();
    shown.sort_by(|a, b| (!a.2.is_dir, a.0, &a.1).cmp(&(!b.2.is_dir, b.0, &b.1)));
    shown.into_iter().map(|(_, _, e)| e.clone()).collect()
}

/// The folder `typed` names when it is an absolute path rather than a
/// filter, as this computer reads it: a pasted `C:\a`, `\\server\share\a`
/// or `\\wsl.localhost\<distro>\a` on Windows (either slash, quoted as
/// "Copy as path" puts it), any `/a` elsewhere. On Windows a `/a` is a path
/// in `backend`'s WSL distro (`/mnt/c/a` is `C:\a`), and names nothing on
/// another backend. `windows` is whether this computer runs Windows.
pub fn typed_path(typed: &str, backend: &Backend, windows: bool) -> Option<String> {
    let typed = typed.trim();
    let typed = ['"', '\'']
        .iter()
        .find_map(|q| typed.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(typed)
        .trim();
    if !windows {
        return typed.starts_with('/').then(|| typed.to_string());
    }
    if typed.starts_with('/') && !typed.starts_with("//") {
        return matches!(backend, Backend::Wsl { .. }).then(|| backend.host_path(typed));
    }
    let unc =
        typed.len() > 2 && typed.starts_with(['\\', '/']) && typed[1..].starts_with(['\\', '/']);
    let mut chars = typed.chars();
    let drive = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars
            .as_str()
            .strip_prefix(':')
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['\\', '/']));
    if !(unc || drive) {
        return None;
    }
    let path = typed.replace('/', r"\");
    // `C:` alone is the drive's current folder; its root is meant.
    Some(if path.len() == 2 { path + r"\" } else { path })
}

/// One segment of the path the explorer shows: its label, and the folder
/// (as this computer reads it) a click on it goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub label: String,
    pub path: String,
}

/// `dir`'s segments as `backend`'s WSL distro reads them, when `dir` is in
/// its share: the distro's name for its root (`/`), then each folder of the
/// Linux path, the way an editor attached to WSL shows it. `None` for any
/// other folder, whose own components show.
pub fn distro_crumbs(dir: &str, backend: &Backend) -> Option<Vec<Crumb>> {
    let Backend::Wsl { distro } = backend else {
        return None;
    };
    let linux = backend.distro_path(dir)?;
    let mut crumbs = vec![Crumb {
        label: distro.clone(),
        path: backend.host_path("/"),
    }];
    let mut at = String::new();
    for part in linux.split('/').filter(|part| !part.is_empty()) {
        at.push('/');
        at.push_str(part);
        crumbs.push(Crumb {
            label: part.to_string(),
            path: backend.host_path(&at),
        });
    }
    Some(crumbs)
}

#[cfg(test)]
mod tests {
    use super::{Crumb, Entry, distro_crumbs, typed_path, visible};
    use crate::backend::Backend;

    fn entry(name: &str, is_dir: bool) -> Entry {
        Entry {
            name: name.into(),
            is_dir,
        }
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn folders_come_first_and_dotfiles_need_a_dot() {
        let entries = [
            entry("readme.md", false),
            entry("src", true),
            entry(".git", true),
            entry("Cargo.toml", false),
            entry("crates", true),
            entry(".env", false),
        ];
        assert_eq!(
            names(&visible(&entries, "")),
            ["crates", "src", "Cargo.toml", "readme.md"]
        );
        assert_eq!(names(&visible(&entries, ".")), [".git", ".env"]);
    }

    #[test]
    fn typing_filters_by_fuzzy_match_keeping_folders_first() {
        let entries = [
            entry("crates", true),
            entry("Cargo.lock", false),
            entry("docs", true),
            entry("cargo-notes", true),
        ];
        assert_eq!(
            names(&visible(&entries, "CAR")),
            ["cargo-notes", "Cargo.lock"]
        );
        assert!(visible(&entries, "zzz").is_empty());
    }

    fn wsl() -> Backend {
        Backend::Wsl {
            distro: "Ubuntu-24.04".into(),
        }
    }

    #[test]
    fn a_pasted_windows_path_names_a_folder_on_windows_only() {
        for (typed, folder) in [
            (r"C:\Users\me\code", r"C:\Users\me\code"),
            ("c:/Users/me", r"c:\Users\me"),
            ("D:", r"D:\"),
            (r#"  "C:\Program Files\app"  "#, r"C:\Program Files\app"),
            (
                r"\\wsl.localhost\Ubuntu-24.04\home\me",
                r"\\wsl.localhost\Ubuntu-24.04\home\me",
            ),
            ("//wsl$/Debian/srv", r"\\wsl$\Debian\srv"),
            (r"\\server\share", r"\\server\share"),
        ] {
            assert_eq!(
                typed_path(typed, &Backend::Local, true).as_deref(),
                Some(folder),
                "{typed}"
            );
            assert_eq!(typed_path(typed, &wsl(), true).as_deref(), Some(folder));
        }
        // Filters, not paths.
        for typed in ["src", "C:relative", "ab:", r"\", "", "  ", ".git", "~"] {
            assert_eq!(typed_path(typed, &wsl(), true), None, "{typed}");
        }
        assert_eq!(typed_path(r"C:\Users", &Backend::Local, false), None);
    }

    #[test]
    fn a_linux_path_on_windows_is_in_the_selected_distro() {
        assert_eq!(
            typed_path("/home/me/project", &wsl(), true).as_deref(),
            Some(r"\\wsl.localhost\Ubuntu-24.04\home\me\project")
        );
        assert_eq!(
            typed_path("'/'", &wsl(), true).as_deref(),
            Some(r"\\wsl.localhost\Ubuntu-24.04\")
        );
        assert_eq!(
            typed_path("/mnt/c/Users/me", &wsl(), true).as_deref(),
            Some(r"C:\Users\me")
        );
        // No distro to read it in.
        assert_eq!(typed_path("/home/me", &Backend::Local, true), None);
        let command = Backend::Command {
            prefix: vec!["orb".into()],
        };
        assert_eq!(typed_path("/home/me", &command, true), None);
    }

    #[test]
    fn elsewhere_any_absolute_path_names_a_folder() {
        assert_eq!(
            typed_path(" /home/me/code ", &Backend::Local, false).as_deref(),
            Some("/home/me/code")
        );
        assert_eq!(typed_path("/", &wsl(), false).as_deref(), Some("/"));
        for typed in ["src", "~/code", ".config"] {
            assert_eq!(typed_path(typed, &Backend::Local, false), None, "{typed}");
        }
    }

    #[test]
    fn a_folder_in_the_distro_reads_as_its_linux_path() {
        let crumb = |label: &str, path: &str| Crumb {
            label: label.into(),
            path: path.into(),
        };
        let root = crumb("Ubuntu-24.04", r"\\wsl.localhost\Ubuntu-24.04\");
        for dir in [
            r"\\wsl.localhost\Ubuntu-24.04\home\me\",
            r"\\wsl$\ubuntu-24.04\home\me",
            r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\me",
        ] {
            assert_eq!(
                distro_crumbs(dir, &wsl()),
                Some(vec![
                    root.clone(),
                    crumb("home", r"\\wsl.localhost\Ubuntu-24.04\home"),
                    crumb("me", r"\\wsl.localhost\Ubuntu-24.04\home\me"),
                ]),
                "{dir}"
            );
        }
        assert_eq!(
            distro_crumbs(r"\\wsl.localhost\Ubuntu-24.04", &wsl()),
            Some(vec![root])
        );
        // Windows folders, another distro and other backends keep their own.
        for dir in [r"C:\Users\me", r"\\wsl.localhost\Debian\home", "/home/me"] {
            assert_eq!(distro_crumbs(dir, &wsl()), None, "{dir}");
        }
        assert_eq!(
            distro_crumbs(r"\\wsl.localhost\Ubuntu-24.04\home", &Backend::Local),
            None
        );
    }
}
