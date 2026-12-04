//! Where a skill comes from, as Pi's `get_commands` reports it in each
//! command's `sourceInfo` (`path`, `source`, `scope`, `origin`): an installed
//! package (`npm:…`, `git:…`), a skills folder Pi scans or settings list, or
//! the launch command line (`--skill`, how Gentle Shell loads its own). Only
//! what the backend says: no `sourceInfo` is an unknown source, never a guess
//! from the skill's name.

use serde_json::Value;
use std::path::{MAIN_SEPARATOR, Path};

/// Whose resources the skill belongs to (`sourceInfo.scope`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillScope {
    /// The user's agent home, for every project.
    User,
    /// The project's own `.pi` settings or folders.
    Project,
    /// This run only.
    Temporary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillSource {
    /// An installed package, by the spec it was installed from
    /// (`npm:pi-btw`, `git:github.com/owner/repo`).
    Package {
        spec: String,
        scope: Option<SkillScope>,
    },
    /// A skills folder Pi scans or settings list: the folder holding the
    /// skill, with the home folder as `~`.
    Folder {
        dir: String,
        scope: Option<SkillScope>,
    },
    /// Passed on the launch command line: the npm package whose files hold
    /// it when its path says so, else the folder holding it.
    Launch { from: String },
    /// The backend does not say (older peers send no `sourceInfo`).
    Unknown,
}

impl SkillSource {
    /// The source in a `get_commands` command's `sourceInfo`; `home` is the
    /// user's home folder, shown as `~`.
    pub fn from_info(info: &Value, home: Option<&Path>) -> Self {
        let text = |key: &str| info[key].as_str().filter(|text| !text.is_empty());
        let scope = match text("scope") {
            Some("user") => Some(SkillScope::User),
            Some("project") => Some(SkillScope::Project),
            Some("temporary") => Some(SkillScope::Temporary),
            _ => None,
        };
        if text("origin") == Some("package") {
            return text("source").map_or(Self::Unknown, |spec| Self::Package {
                spec: spec.to_string(),
                scope,
            });
        }
        // `builtin:…` and `<inline:…>` name no file to point at.
        let Some(file) = text("path")
            .filter(|path| !path.starts_with("builtin:") && !path.starts_with('<'))
            .map(Path::new)
        else {
            return Self::Unknown;
        };
        // A skill is a folder with `SKILL.md`, or a lone `.md` in a skills
        // folder: either way, the folder that holds it.
        let skill = if file.ends_with("SKILL.md") {
            file.parent()
        } else {
            Some(file)
        };
        let Some(folder) = skill.and_then(Path::parent) else {
            return Self::Unknown;
        };
        let dir = || shown(folder, home);
        if text("source") == Some("cli") {
            return Self::Launch {
                from: npm_package(file).unwrap_or_else(dir),
            };
        }
        Self::Folder { dir: dir(), scope }
    }
}

/// `path` with the home folder as `~`.
fn shown(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~{MAIN_SEPARATOR}{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The package of the innermost `node_modules` in `path`, scope included
/// (`@scope/name`).
fn npm_package(path: &Path) -> Option<String> {
    let parts: Vec<&str> = path.iter().filter_map(|part| part.to_str()).collect();
    let at = parts.iter().rposition(|part| *part == "node_modules")?;
    match parts.get(at + 1..)? {
        [scope, name, ..] if scope.starts_with('@') => Some(format!("{scope}/{name}")),
        [name, _, ..] => Some((*name).to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source(info: Value) -> SkillSource {
        SkillSource::from_info(&info, Some(Path::new("/home/ana")))
    }

    #[test]
    fn a_package_skill_is_named_by_the_spec_it_was_installed_from() {
        assert_eq!(
            source(json!({
                "path": "/home/ana/.gentle-shell/agent/git/github.com/o/r/skills/docs/SKILL.md",
                "source": "git:github.com/o/r",
                "scope": "project",
                "origin": "package",
                "baseDir": "/home/ana/.gentle-shell/agent/git/github.com/o/r",
            })),
            SkillSource::Package {
                spec: "git:github.com/o/r".into(),
                scope: Some(SkillScope::Project),
            }
        );
    }

    #[test]
    fn a_scanned_skill_is_named_by_the_folder_holding_it() {
        assert_eq!(
            source(json!({
                "path": "/home/ana/.agents/skills/find-skills/SKILL.md",
                "source": "auto",
                "scope": "user",
                "origin": "top-level",
            })),
            SkillSource::Folder {
                dir: format!("~{MAIN_SEPARATOR}.agents/skills"),
                scope: Some(SkillScope::User),
            }
        );
        // A lone `.md` skill sits in the skills folder itself; outside the
        // home folder the path stays whole.
        assert_eq!(
            source(json!({
                "path": "/srv/app/.pi/skills/deploy.md",
                "source": "local",
                "scope": "project",
                "origin": "top-level",
            })),
            SkillSource::Folder {
                dir: "/srv/app/.pi/skills".into(),
                scope: Some(SkillScope::Project),
            }
        );
    }

    #[test]
    fn a_launch_skill_is_named_by_its_npm_package_when_the_path_has_one() {
        let launched = |path: &str| {
            source(json!({
                "path": path,
                "source": "cli",
                "scope": "temporary",
                "origin": "top-level",
            }))
        };
        assert_eq!(
            launched(
                "/home/ana/.gentle-shell/versions/5/node_modules/.pnpm/gentle-pi@5.1.0/node_modules/gentle-pi/skills/design/SKILL.md"
            ),
            SkillSource::Launch {
                from: "gentle-pi".into()
            }
        );
        assert_eq!(
            launched("/opt/node_modules/@acme/kit/skills/lint/SKILL.md"),
            SkillSource::Launch {
                from: "@acme/kit".into()
            }
        );
        assert_eq!(
            launched("/home/ana/work/skills/review/SKILL.md"),
            SkillSource::Launch {
                from: format!("~{MAIN_SEPARATOR}work/skills"),
            }
        );
    }

    #[test]
    fn without_a_usable_source_info_the_source_is_unknown() {
        for info in [
            Value::Null,
            json!({"source": "auto", "scope": "user", "origin": "top-level"}),
            json!({"path": "<inline:x>", "source": "inline", "origin": "top-level"}),
            json!({"path": "/a/SKILL.md", "scope": "user", "origin": "package"}),
        ] {
            assert_eq!(source(info), SkillSource::Unknown);
        }
    }
}
