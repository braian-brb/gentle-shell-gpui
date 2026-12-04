//! Where a folder sits inside its git repository: the path to show when the
//! folder is nested in a larger one, and which of the repository's worktrees
//! holds it. Paths are compared as text so the same rules (and tests) hold on
//! every operating system.

use super::refs::Worktree;
use crate::paths::{normalize, same, strip_dir};

/// The repository's top level, shortened with `~` under `home`, when `root`
/// is a folder strictly inside it; `None` when `root` is the top level itself
/// or the two do not line up (never a guess).
///
/// `git rev-parse --show-toplevel` prints forward slashes; the folder may
/// come with backslashes or as a `\\?\` path. `ignore_case` is for file
/// systems that do not tell `Repo` from `repo` apart (ASCII letters only: a
/// name that differs in the case of another letter shows no notice).
///
/// Names are plain text: spaces and accents need no special handling.
pub fn nested_repository(
    root: &str,
    toplevel: &str,
    home: Option<&str>,
    ignore_case: bool,
) -> Option<String> {
    let root = normalize(root);
    let top = normalize(toplevel);
    strip_dir(&root, &top, ignore_case)?;
    Some(shorten(top, home, ignore_case))
}

/// `path` for display: shortened with `~` under `home`, with forward
/// slashes and no `\\?\` prefix.
pub fn shortened(path: &str, home: Option<&str>, ignore_case: bool) -> String {
    shorten(normalize(path), home, ignore_case)
}

fn shorten(path: String, home: Option<&str>, ignore_case: bool) -> String {
    if let Some(home) = home.map(normalize) {
        if same(&path, &home, ignore_case) {
            return "~".to_string();
        }
        if let Some(rest) = strip_dir(&path, &home, ignore_case) {
            return format!("~/{rest}");
        }
    }
    // `/` and a drive root lose their slash when trimmed; give it back.
    let root_only = path.is_empty() || (path.len() == 2 && path.ends_with(':'));
    if root_only { format!("{path}/") } else { path }
}

/// The worktree, among those git lists for a repository
/// ([`super::refs::parse_worktrees`]), that holds `folder`: the deepest one
/// that is `folder` or one of its parents, since a linked worktree can sit
/// inside the main one's folder. A bare repository's entry holds no work
/// tree. `None` when `folder` is in none of them.
pub fn containing_worktree<'a>(
    worktrees: &'a [Worktree],
    folder: &str,
    ignore_case: bool,
) -> Option<&'a Worktree> {
    let folder = normalize(folder);
    worktrees
        .iter()
        .filter(|tree| !tree.bare)
        .filter_map(|tree| {
            let dir = normalize(&tree.path.to_string_lossy());
            (same(&folder, &dir, ignore_case) || strip_dir(&folder, &dir, ignore_case).is_some())
                .then_some((dir.len(), tree))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, tree)| tree)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Worktree, containing_worktree, nested_repository, shortened};

    fn nested(root: &str, top: &str) -> Option<String> {
        nested_repository(root, top, Some("/home/me"), false)
    }

    #[test]
    fn the_top_level_itself_shows_nothing() {
        assert_eq!(nested("/work/repo", "/work/repo"), None);
        assert_eq!(nested("/work/repo/", "/work/repo"), None);
    }

    #[test]
    fn a_nested_folder_names_the_repository() {
        assert_eq!(
            nested("/work/repo/app/ui", "/work/repo"),
            Some("/work/repo".to_string())
        );
        assert_eq!(nested("/a", "/"), Some("/".to_string()));
    }

    #[test]
    fn a_folder_that_only_shares_a_name_prefix_is_not_inside() {
        assert_eq!(nested("/work/repo-two", "/work/repo"), None);
        assert_eq!(nested("/other/repo/sub", "/work/repo"), None);
    }

    #[test]
    fn the_home_folder_is_shortened() {
        assert_eq!(
            nested("/home/me/code/repo/sub", "/home/me/code/repo"),
            Some("~/code/repo".to_string())
        );
        assert_eq!(nested("/home/me/sub", "/home/me"), Some("~".to_string()));
        assert_eq!(
            nested("/home/meow/x/sub", "/home/meow/x"),
            Some("/home/meow/x".to_string())
        );
        assert_eq!(
            nested_repository("/work/repo/sub", "/work/repo", None, false),
            Some("/work/repo".to_string())
        );
    }

    #[test]
    fn windows_paths_compare_across_separators_and_verbatim_prefixes() {
        let home = Some("C:\\Users\\me");
        assert_eq!(
            nested_repository("C:\\Users\\me\\repo\\sub", "C:/Users/me/repo", home, true),
            Some("~/repo".to_string())
        );
        assert_eq!(
            nested_repository(
                "\\\\?\\C:\\Users\\me\\repo\\sub",
                "C:/Users/me/repo",
                None,
                true
            ),
            Some("C:/Users/me/repo".to_string())
        );
        assert_eq!(
            nested_repository("\\\\?\\C:\\Users\\me\\repo", "C:/Users/me/repo", None, true),
            None
        );
    }

    #[test]
    fn letter_case_only_matters_on_case_sensitive_file_systems() {
        let (root, top) = ("c:/users/ME/repo/sub", "C:/Users/me/repo");
        assert_eq!(
            nested_repository(root, top, None, true),
            Some("C:/Users/me/repo".to_string())
        );
        assert_eq!(nested_repository(root, top, None, false), None);
    }

    #[test]
    fn extended_unc_names_the_repository() {
        assert_eq!(
            nested_repository(
                r"\\?\UNC\server\share\repo\sub",
                "//server/share/repo",
                None,
                true
            ),
            Some("//server/share/repo".to_string())
        );
    }

    #[test]
    fn a_drive_root_stays_absolute() {
        assert_eq!(
            nested_repository("C:/sub", "C:/", None, true),
            Some("C:/".to_string())
        );
    }

    #[test]
    fn a_backslash_in_a_unix_name_is_part_of_the_name() {
        assert_eq!(
            nested_repository(r"/tmp/repo\name/sub", r"/tmp/repo\name", None, false),
            Some(r"/tmp/repo\name".to_string())
        );
        assert_eq!(nested(r"/tmp/a\b", "/tmp/a/b"), None);
    }

    #[test]
    fn spaces_and_accents_are_ordinary_characters() {
        assert_eq!(
            nested(
                "/home/me/Mi música/repo ñ/sub dir",
                "/home/me/Mi música/repo ñ"
            ),
            Some("~/Mi música/repo ñ".to_string())
        );
        assert_eq!(
            nested_repository(
                "C:\\Users\\José Pérez\\Documentos\\repo\\sub",
                "C:/Users/José Pérez/Documentos/repo",
                Some("C:\\Users\\José Pérez"),
                true
            ),
            Some("~/Documentos/repo".to_string())
        );
        // A name that only differs in a non-ASCII letter's case is not matched
        // (no notice rather than a wrong one), and never panics mid-character.
        assert_eq!(
            nested_repository("/x/Ñandú/sub", "/x/ñandú", None, true),
            None
        );
        assert_eq!(nested("/x/é", "/x/a"), None);
    }

    fn trees(paths: &[&str]) -> Vec<Worktree> {
        paths
            .iter()
            .map(|path| Worktree {
                path: PathBuf::from(path),
                ..Worktree::default()
            })
            .collect()
    }

    fn holding<'a>(trees: &'a [Worktree], folder: &str, ignore_case: bool) -> Option<&'a str> {
        containing_worktree(trees, folder, ignore_case).and_then(|tree| tree.path.to_str())
    }

    #[test]
    fn a_folder_belongs_to_the_worktree_it_sits_in() {
        let all = trees(&[
            "/code/shop",
            "/code/shop.worktrees/login",
            "/code/shop.worktrees/login-2",
        ]);
        assert_eq!(holding(&all, "/code/shop", false), Some("/code/shop"));
        assert_eq!(
            holding(&all, "/code/shop/src/ui", false),
            Some("/code/shop")
        );
        assert_eq!(
            holding(&all, "/code/shop.worktrees/login/", false),
            Some("/code/shop.worktrees/login")
        );
        assert_eq!(
            holding(&all, "/code/shop.worktrees/login-2/src", false),
            Some("/code/shop.worktrees/login-2")
        );
        // Sharing a name's start is not being inside.
        assert_eq!(holding(&all, "/code/shop-old", false), None);
        assert_eq!(holding(&all, "/code", false), None);
    }

    #[test]
    fn a_worktree_inside_the_main_one_wins_over_it() {
        let all = trees(&["/code/shop", "/code/shop/worktrees/hotfix"]);
        assert_eq!(
            holding(&all, "/code/shop/worktrees/hotfix/src", false),
            Some("/code/shop/worktrees/hotfix")
        );
        assert_eq!(
            holding(&all, "/code/shop/worktrees", false),
            Some("/code/shop")
        );
    }

    #[test]
    fn a_bare_repository_holds_no_work_tree() {
        let mut all = trees(&["/srv/repo.git", "/srv/wt"]);
        all[0].bare = true;
        assert_eq!(holding(&all, "/srv/repo.git/hooks", false), None);
        assert_eq!(holding(&all, "/srv/wt", false), Some("/srv/wt"));
    }

    #[test]
    fn windows_worktrees_match_any_separator_prefix_and_case() {
        // git lists `C:/…`; a tab's folder comes with backslashes, a
        // verbatim prefix or another letter case.
        let all = trees(&["C:/src/app", "C:/src/worktrees/pbe-22048-1.65.2"]);
        let tab = r"\\?\c:\SRC\worktrees\pbe-22048-1.65.2\crates";
        assert_eq!(
            holding(&all, tab, true),
            Some("C:/src/worktrees/pbe-22048-1.65.2")
        );
        assert_eq!(holding(&all, tab, false), None);
        assert_eq!(holding(&all, r"C:\src\app", true), Some("C:/src/app"));
    }

    #[test]
    fn a_shown_path_is_shortened_under_home() {
        let home = Some("/home/me");
        assert_eq!(
            shortened("/home/me/code/shop.worktrees/login/", home, false),
            "~/code/shop.worktrees/login"
        );
        assert_eq!(shortened("/srv/wt", home, false), "/srv/wt");
        assert_eq!(
            shortened(r"\\?\C:\Users\Me\wt", Some(r"C:\Users\me"), true),
            "~/wt"
        );
    }
}
