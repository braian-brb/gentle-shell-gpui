//! zanagsu: a terminal survives a hot reload's drop and is taken back by key.

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, TestAppContext};

use super::TerminalView;

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|stat| !stat.split(' ').nth(2).is_some_and(|s| s == "Z"))
}

#[gpui::test]
fn a_terminal_is_parked_on_reload_and_taken_back(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let argv = vec![
        "sh".to_string(),
        "-c".to_string(),
        "echo hola-keep; exec sleep 600".to_string(),
    ];
    let key = "tab-1".to_string();
    let cwd = std::env::temp_dir();

    let view = cx.update(|window, cx| {
        let (key, cwd, argv) = (key.clone(), cwd.clone(), argv.clone());
        cx.new(|cx| TerminalView::kept(key, cwd, Some(argv), window, cx))
    });
    let pid = cx.read(|cx| view.read(cx).pid()).expect("pid");
    wait("first output", || {
        cx.read(|cx| view.read(cx).screen_text())
            .contains("hola-keep")
    });
    let screen = cx.read(|cx| view.read(cx).screen_text());
    let had_idle = cx.read(|cx| view.read(cx).shell_idle.is_some());

    // A reload: the view goes away while the base says so.
    let _lock = gentle_keep::test_lock();
    gentle_keep::set_reloading(true);
    cx.update(|_, _| drop(view));
    cx.run_until_parked();
    gentle_keep::set_reloading(false);
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "the child survived the reload");

    let view = cx.update(|window, cx| {
        let (key, cwd) = (key.clone(), cwd.clone());
        cx.new(|cx| TerminalView::kept(key, cwd, None, window, cx))
    });
    assert_eq!(cx.read(|cx| view.read(cx).pid()), Some(pid), "same child");
    assert_eq!(
        cx.read(|cx| view.read(cx).screen_text()),
        screen,
        "same screen"
    );
    let has_idle = cx.read(|cx| view.read(cx).shell_idle.is_some());
    assert_eq!(has_idle, had_idle, "idle probe as before");
    println!(
        "kept pid {pid}, screen first line: {:?}",
        screen.lines().next()
    );

    // A real close still ends it.
    cx.update(|_, _| drop(view));
    cx.run_until_parked();
    wait("child ended on a real close", || !alive(pid));
}
