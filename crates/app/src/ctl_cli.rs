//! zanagsu: `gentle-shell-gpui ctl state|overlay close`, the client of the
//! running app's control socket (`features::workspace::ctl`).

use std::path::PathBuf;

const USAGE: &str = "usage: gentle-shell-gpui ctl state | ctl overlay close";

/// `$GS_CTL_SOCK`, else `$XDG_RUNTIME_DIR/gentle-shell-gpui/ctl.sock`.
pub fn socket_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GS_CTL_SOCK").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("gentle-shell-gpui").join("ctl.sock"))
}

pub fn run(args: Vec<String>) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let request = match args.as_slice() {
        ["state"] => serde_json::json!({ "cmd": "state" }),
        ["overlay", "close"] => serde_json::json!({ "cmd": "overlay.close" }),
        ["-h" | "--help"] | [] => {
            println!("{USAGE}");
            return if args.is_empty() { 2 } else { 0 };
        }
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let Some(path) = socket_path() else {
        eprintln!("gentle-shell-gpui ctl: no $XDG_RUNTIME_DIR");
        return 1;
    };
    match send(&path, &request.to_string()) {
        Ok(reply) => {
            println!("{reply}");
            let ok = serde_json::from_str::<serde_json::Value>(&reply)
                .ok()
                .and_then(|v| v["ok"].as_bool())
                .unwrap_or(false);
            if ok { 0 } else { 1 }
        }
        Err(error) => {
            eprintln!(
                "gentle-shell-gpui ctl: the app doesn't answer on {} ({error}); is it running?",
                path.display()
            );
            1
        }
    }
}

#[cfg(unix)]
fn send(path: &std::path::Path, line: &str) -> std::io::Result<String> {
    use std::io::{BufRead as _, BufReader, Write as _};
    let stream = std::os::unix::net::UnixStream::connect(path)?;
    let timeout = Some(std::time::Duration::from_secs(5));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    (&stream).write_all(format!("{line}\n").as_bytes())?;
    let mut reply = String::new();
    BufReader::new(&stream).read_line(&mut reply)?;
    if reply.trim().is_empty() {
        return Err(std::io::Error::other("empty reply"));
    }
    Ok(reply.trim_end().to_string())
}

#[cfg(not(unix))]
fn send(_: &std::path::Path, _: &str) -> std::io::Result<String> {
    Err(std::io::Error::other("ctl needs a Unix socket"))
}
