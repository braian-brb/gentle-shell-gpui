//! zanagsu: images a followed pane's prompt carries. Claude Code's box turns
//! a pasted image file path into its own `[Image #N]` attachment (base64 in
//! the transcript), so each image goes to a file and its path is pasted on
//! its own before the text.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use base64::Engine;
use pane_host::PaneHost;
use serde_json::Value;

/// How long a pasted path may take to show as an attachment in the box.
/// Claude Code reads the file after the paste, so text and Enter sent right
/// behind it go out first and the image stays behind in the box.
#[cfg(not(test))]
const ATTACH_WAIT: Duration = Duration::from_secs(3);
#[cfg(test)]
const ATTACH_WAIT: Duration = Duration::ZERO;
/// The most all of one prompt's images wait together: the bridge's command
/// thread is held meanwhile (no abort, no other prompt).
#[cfg(not(test))]
const TOTAL_WAIT: Duration = Duration::from_secs(4);
#[cfg(test)]
const TOTAL_WAIT: Duration = Duration::ZERO;
const ATTACH_POLL: Duration = Duration::from_millis(50);
/// Screen reads that may fail before the waiting stops (it cannot tell).
const READ_MISSES: usize = 2;

/// zanagsu: aborts the stdin reader saw and the bridge handled. One pending
/// (seen, not handled yet: it waits behind the prompt pasting) stops the
/// paste, so the abort does not wait the images out.
static ABORTS_SEEN: AtomicUsize = AtomicUsize::new(0);
static ABORTS_DONE: AtomicUsize = AtomicUsize::new(0);

/// The stdin reader read an `abort` command.
pub fn abort_seen() {
    ABORTS_SEEN.fetch_add(1, Ordering::SeqCst);
}

/// The bridge handled an `abort` (never counted past the ones seen).
pub fn abort_done() {
    let seen = ABORTS_SEEN.load(Ordering::SeqCst);
    let _ = ABORTS_DONE.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |done| {
        (done < seen).then_some(done + 1)
    });
}

fn abort_pending() -> bool {
    ABORTS_SEEN.load(Ordering::SeqCst) > ABORTS_DONE.load(Ordering::SeqCst)
}

/// Paste each path into `pane` on its own, waiting for the box to show its
/// `[Image #N]` before the next one. `pasted` counts the ones already in the
/// box: a retry (the prompt refused over an ask) goes on after them instead
/// of pasting them again.
pub fn paste(host: &dyn PaneHost, pane: u64, paths: &[PathBuf], pasted: &mut usize) -> Result<()> {
    paste_within(host, pane, paths, ATTACH_WAIT, TOTAL_WAIT, pasted)
}

fn paste_within(
    host: &dyn PaneHost,
    pane: u64,
    paths: &[PathBuf],
    wait: Duration,
    total: Duration,
    pasted: &mut usize,
) -> Result<()> {
    let deadline = Instant::now() + total;
    let mut misses = 0;
    for path in paths.iter().skip(*pasted) {
        if abort_pending() {
            anyhow::bail!("aborted while pasting images");
        }
        let before = attached(host, pane);
        if before.is_none() {
            misses += 1;
        }
        host.send(pane, &path.to_string_lossy(), false)?;
        *pasted += 1;
        let start = Instant::now();
        while misses < READ_MISSES
            && start.elapsed() < wait
            && Instant::now() < deadline
            && !abort_pending()
        {
            match attached(host, pane) {
                Some(now) if now > before.unwrap_or(0) => break,
                Some(_) => {}
                None => misses += 1,
            }
            std::thread::sleep(ATTACH_POLL);
        }
    }
    if abort_pending() && !paths.is_empty() {
        anyhow::bail!("aborted while pasting images");
    }
    Ok(())
}

/// The `[Image #N]` attachments in the box: after the last `›` on screen
/// (the image previews sit between the box's rule and its line, so the
/// host's `draft` does not see it). None when the screen cannot be read.
fn attached(host: &dyn PaneHost, pane: u64) -> Option<usize> {
    host.screen(pane).and_then(|screen| {
        screen
            .rsplit_once('›')
            .map(|(_, rest)| rest.matches("[Image #").count())
    })
}

/// Write each `{"data": <base64>, "mimeType": ...}` of the app's prompt to a
/// file of its own, in the order given.
pub fn save(images: &[Value]) -> Result<Vec<PathBuf>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or_default();
    images
        .iter()
        .enumerate()
        .map(|(index, image)| {
            let data = image["data"].as_str().unwrap_or_default();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data.trim())
                .context("an attached image is not base64")?;
            let extension = match image["mimeType"].as_str().unwrap_or_default() {
                "image/jpeg" | "image/jpg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                _ => "png",
            };
            let name = format!("{}-{stamp}-{index}.{extension}", std::process::id());
            write(&name, &bytes)
        })
        .collect()
}

/// `name` in the runtime folder (memory, gone at logout), or the temp one
/// when that one cannot take it.
fn write(name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let mut last = None;
    for base in runtime.into_iter().chain([std::env::temp_dir()]) {
        let dir = base.join("gsg-claude-direct-images");
        let path = dir.join(name);
        match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, bytes)) {
            Ok(()) => return Ok(path),
            Err(error) => {
                last =
                    Some(anyhow::Error::new(error).context(format!("writing {}", path.display())))
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no folder for an attached image")))
}

/// The app's composer stands an `[Image #N]` token in for each image; the
/// pane makes its own when the path is pasted, so the app's would be left
/// dangling as plain text.
pub fn strip_tokens(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(start) = rest.find("[Image #") {
        let after = &rest[start + "[Image #".len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && after[digits..].starts_with(']') {
            out.push_str(&rest[..start]);
            rest = &after[digits + 1..];
            // The space the composer put after the token goes with it.
            rest = rest.strip_prefix(' ').unwrap_or(rest);
        } else {
            out.push_str(&rest[..start + 1]);
            rest = &rest[start + 1..];
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Live: `GSG_IMAGE_PANE=<pane> cargo test -p claude-direct live_paste --
    /// --ignored` against a zterm pane running Claude Code at its box (which
    /// it submits).
    #[test]
    #[ignore]
    fn live_paste() {
        let pane: u64 = std::env::var("GSG_IMAGE_PANE").unwrap().parse().unwrap();
        let host = pane_host::from_config("zterm", "default").unwrap();
        let red = std::env::var("GSG_IMAGE_FILE").unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(red).unwrap());
        let image = json!({"type": "image", "data": data, "mimeType": "image/png"});
        let paths = save(&[image.clone(), image]).unwrap();
        let start = Instant::now();
        paste_within(
            host.as_ref(),
            pane,
            &paths,
            Duration::from_secs(3),
            Duration::from_secs(4),
            &mut 0,
        )
        .unwrap();
        eprintln!("pasted in {:?}", start.elapsed());
        let text = strip_tokens("what colors are [Image #1] [Image #2]? two words");
        host.send(pane, &text, true).unwrap();
    }

    #[test]
    fn tokens_go_and_other_brackets_stay() {
        assert_eq!(
            strip_tokens("compare [Image #1] and [Image #12] "),
            "compare and"
        );
        assert_eq!(strip_tokens("[Image #x] [Image #3"), "[Image #x] [Image #3");
        assert_eq!(
            strip_tokens("[Image #1] line one\nline two"),
            "line one\nline two"
        );
    }

    #[test]
    fn each_image_is_its_own_file_with_its_extension() {
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG fake");
        let paths = save(&[
            json!({"type": "image", "data": png, "mimeType": "image/png"}),
            json!({"type": "image", "data": png, "mimeType": "image/jpeg"}),
        ])
        .unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].extension().unwrap() == "png" && paths[1].extension().unwrap() == "jpg");
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"\x89PNG fake");
        for path in paths {
            let _ = std::fs::remove_file(path);
        }
    }
}
