//! `vptr X Y [click]`: moves a virtual pointer to X,Y (pixels of a W x H
//! output, `VPTR_W`/`VPTR_H`, default 1400x1000) and, with `click`, presses
//! and releases the left button. Uses `zwlr_virtual_pointer_v1` on
//! `$WAYLAND_DISPLAY`, so it only reaches the compositor that names.
use std::time::{Duration, Instant};
use wayland_client::{
    protocol::{wl_pointer::ButtonState, wl_registry, wl_seat},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

#[derive(Default)]
struct State {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<ZwlrVirtualPointerManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, 1, qh, ()));
                }
                "zwlr_virtual_pointer_manager_v1" => {
                    state.manager = Some(registry.bind(name, 2, qh, ()));
                }
                _ => {}
            }
        }
    }
}
wayland_client::delegate_noop!(State: ignore wl_seat::WlSeat);
wayland_client::delegate_noop!(State: ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(State: ZwlrVirtualPointerV1);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize| args.get(i).and_then(|a| a.parse::<u32>().ok());
    let (Some(x), Some(y)) = (num(0), num(1)) else {
        eprintln!("usage: vptr X Y [click]");
        std::process::exit(2);
    };
    let env = |k: &str, d: u32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, h) = (env("VPTR_W", 1400), env("VPTR_H", 1000));
    let conn = Connection::connect_to_env().expect("no wayland display");
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::default();
    conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state).unwrap();
    let manager = state.manager.clone().expect("no virtual pointer manager");
    let pointer = manager.create_virtual_pointer(state.seat.as_ref(), &qh, ());
    let t0 = Instant::now();
    let now = || t0.elapsed().as_millis() as u32;
    let pause = || std::thread::sleep(Duration::from_millis(80));
    // A new virtual pointer gives the seat its pointer capability only now:
    // the app has to see it and bind a wl_pointer before any event reaches
    // it, so wait for that, then hover (two moves) before pressing.
    std::thread::sleep(Duration::from_millis(400));
    for dx in [1, 0] {
        pointer.motion_absolute(now(), x + dx, y, w, h);
        pointer.frame();
        queue.roundtrip(&mut state).unwrap();
        pause();
    }
    if args.get(2).map(String::as_str) == Some("click") {
        pointer.button(now(), 0x110, ButtonState::Pressed);
        pointer.frame();
        queue.roundtrip(&mut state).unwrap();
        pause();
        pointer.button(now(), 0x110, ButtonState::Released);
        pointer.frame();
        queue.roundtrip(&mut state).unwrap();
    }
    pause();
    pointer.destroy();
    queue.roundtrip(&mut state).unwrap();
}
