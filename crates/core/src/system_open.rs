//! Which files and folders a click may hand to the system's default app.
//!
//! The agent's answers and tool cards link paths an untrusted repository or
//! model chose; "open in default app" must never run one. A denylist of
//! executable types can't keep up (scripts, shortcuts, installers, URL files
//! and macro documents differ per system and keep growing), so this is an
//! allowlist of types whose default apps only show them: documents, images,
//! audio and video, and web pages (their scripts run in the browser's
//! sandbox, as any site's). Everything else — source code, archives (an
//! unpacker writes files, a disk image mounts), extensionless files — opens
//! in the app's own viewer instead. A file with its executable bit set is
//! the caller's to refuse too: only it reads the file's metadata.

use std::path::Path;

/// Extensions whose default apps view the file without running it.
#[rustfmt::skip]
const VIEWABLE: &[&str] = &[
    // Text and data.
    "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "yaml", "yml", "toml",
    // Documents (the Office formats that can't hold macros).
    "pdf", "rtf", "docx", "xlsx", "pptx", "odt", "ods", "odp", "pages", "numbers", "key", "epub",
    // Images.
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif", "ico", "svg",
    // Audio and video.
    "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "mp4", "m4v", "mov", "webm", "mkv", "avi",
    // Web pages.
    "html", "htm",
];

/// Whether the system's default app may open `path`. A folder opens in the
/// file manager unless its name has an extension: on macOS such a folder
/// may be a bundle (`.app`, `.pkg`, `.workflow`) that opening launches.
/// A file opens only when its extension is a viewable type ([`VIEWABLE`]).
pub fn safe_to_open(path: &Path, is_dir: bool) -> bool {
    let extension = path.extension().and_then(|ext| ext.to_str());
    if is_dir {
        return extension.is_none();
    }
    extension.is_some_and(|ext| VIEWABLE.iter().any(|ok| ext.eq_ignore_ascii_case(ok)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::safe_to_open;

    fn file(name: &str) -> bool {
        safe_to_open(Path::new(name), false)
    }

    #[test]
    fn documents_and_media_open_in_their_default_app() {
        for name in [
            "notes/README.md",
            "My Folder/upper.txt",
            "report.PDF",
            "slides.pptx",
            "shot.png",
            "demo.mov",
            "site/index.html",
        ] {
            assert!(file(name), "{name} should open");
        }
    }

    #[test]
    fn anything_that_could_run_stays_in_the_app() {
        for name in [
            // Scripts each system hands to an interpreter.
            "deploy.sh",
            "run.command",
            "build.tool",
            "setup.py",
            "gui.pyw",
            "bundle.pyz",
            "install.ps1",
            "module.psm1",
            "task.bat",
            "task.cmd",
            "payload.js",
            "payload.jse",
            "macro.vbs",
            "macro.vbe",
            "job.wsf",
            "page.hta",
            "flow.scpt",
            "flow.applescript",
            "server.jar",
            // Things that install, change settings or point elsewhere.
            "Setup.exe",
            "Setup.msi",
            "patch.msp",
            "driver.inf",
            "keys.reg",
            "help.chm",
            "shortcut.lnk",
            "site.url",
            "app.appref-ms",
            "panel.settingcontent-ms",
            "launcher.desktop",
            "Tool.AppImage",
            "Image.dmg",
            "Installer.pkg",
            "archive.zip",
            // Office files that can carry macros.
            "budget.xlsm",
            "letter.docm",
            "old.doc",
            // Source code and files without an extension.
            "main.rs",
            "Makefile",
            "deploy",
            ".env",
        ] {
            assert!(!file(name), "{name} should stay in the app");
        }
    }

    #[test]
    fn a_folder_opens_unless_its_name_could_make_it_a_bundle() {
        assert!(safe_to_open(Path::new("/work/src"), true));
        assert!(safe_to_open(Path::new("/work/.github"), true));
        assert!(!safe_to_open(Path::new("/Applications/Tool.app"), true));
        assert!(!safe_to_open(Path::new("/tmp/Automate.workflow"), true));
        // A folder named like a document is still a folder: it may be a
        // bundle in disguise.
        assert!(!safe_to_open(Path::new("/tmp/notes.txt"), true));
    }
}
