//! The reloadable UI: `hot_ui_mount` builds the root view the base shows.
//!
//! It also carries one case per reload rule (see ../README.md): an action
//! with a key binding, a global whose layout changes between builds, a timer
//! task and an `observe_global`. Every case prints `hot-ui[<TEXT>] ...` to
//! stderr so the e2e can tell which build ran.
use std::any::TypeId;
// The Action derive expands to `gpui::...`: the name must exist at the crate root.
use hot_gpui::gpui;
use std::time::Duration;

use hot_gpui::gpui::{
    AnyView, App, AppContext, BorrowAppContext, Bounds, Context, Element, ElementId, FocusHandle, Global,
    GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, KeyBinding, LayoutId, ParentElement,
    Pixels, Render, Style, Styled, Window, actions, div, px, rgb,
};

/// Changed by the e2e test before a rebuild; shown in the window and its title.
pub const TEXT: &str = match option_env!("HOT_UI_TEXT") {
    Some(t) => t,
    None => "hot-ui v1",
};

/// The base fingerprint this build was compiled against: plain data, so the
/// base reads it before calling any code of this `.so`.
#[unsafe(no_mangle)]
pub static HOT_UI_BASE_ID: [u8; 16] = hot_gpui::base_id();

/// A build whose text ends in '2' gets a bigger global: the layout changes.
const PAD: usize = if TEXT.as_bytes()[TEXT.len() - 1] == b'2' { 64 } else { 1 };

actions!(hot, [Ping, GlobalPing]);

/// App state kept in a GPUI global; its size differs between v1 and v2.
struct State {
    ticks: u64,
    pad: [u64; PAD],
}
impl Global for State {}

struct Root {
    focus: FocusHandle,
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("hot")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Ping, _, _| eprintln!("hot-ui[{TEXT}] ping (view handler)")))
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgb(0x203040))
            .text_color(rgb(0xffffff))
            .text_size(px(48.))
            .child(TEXT)
            .child(Probe)
    }
}

/// Called by the base on load and on every reload, inside the same window.
/// Rust ABI on purpose: base and UI share the same compiler and GPUI build
/// (a different `libhot_gpui.so` would not even resolve its symbols).
#[unsafe(no_mangle)]
pub fn hot_ui_mount(window: &mut Window, cx: &mut App) -> AnyView {
    window.set_window_title(TEXT);
    eprintln!(
        "hot-ui[{TEXT}] mount: TypeId(State)={:?} TypeId(Ping)={:?} size_of(State)={} previous State present={}",
        TypeId::of::<State>(),
        TypeId::of::<Ping>(),
        std::mem::size_of::<State>(),
        cx.has_global::<State>(),
    );

    // Rule: key bindings are replaced, never added on top of the old build's.
    if std::env::var_os("HOT_NO_CLEAR_KEYS").is_none() {
        cx.clear_key_bindings();
    }
    cx.bind_keys([
        KeyBinding::new("ctrl-p", Ping, Some("hot")),
        KeyBinding::new("ctrl-g", GlobalPing, None),
    ]);
    // The case the rules forbid: an app-wide action listener (no way to remove it).
    cx.on_action(|_: &GlobalPing, _| eprintln!("hot-ui[{TEXT}] globalping (cx.on_action)"));

    // Rule: every global of the UI is set again BEFORE anything reads it.
    cx.set_global(State { ticks: 0, pad: [0; PAD] });

    // The case the rules forbid: an app-wide task, detached, that outlives the view.
    cx.spawn(async move |cx| {
        for _ in 0..1000 {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            eprintln!("hot-ui[{TEXT}] tick (app task, detached)");
        }
    })
    .detach();
    // ...and an observe_global kept alive forever.
    cx.observe_global::<State>(|cx| {
        let s = cx.global::<State>();
        eprintln!("hot-ui[{TEXT}] observe_global (app, detached) ticks={} pad={}", s.ticks, s.pad.len());
    })
    .detach();

    let root = cx.new(|cx: &mut Context<Root>| {
        // The allowed form: tasks and subscriptions owned by the root view.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let alive = this.update(cx, |_, cx| {
                    cx.update_global::<State, _>(|s, _| s.ticks += 1);
                });
                if alive.is_err() {
                    eprintln!("hot-ui[{TEXT}] tick (view task) ends: view dropped");
                    break;
                }
                eprintln!("hot-ui[{TEXT}] tick (view task)");
            }
        })
        .detach();
        cx.observe_global::<State>(|_, cx| {
            let s = cx.global::<State>();
            eprintln!("hot-ui[{TEXT}] observe_global (view) ticks={} pad={}", s.ticks, s.pad.len());
        })
        .detach();
        Root { focus: cx.focus_handle() }
    });
    let focus = root.read(cx).focus.clone();
    window.focus(&focus, cx);
    root.into()
}

/// Element state kept by GPUI between frames, indexed by `TypeId`; its layout
/// changes between v1 and v2 like `State`. Every slot of `pad` holds `PAD`:
/// a state written by another build shows up as a wrong length or value.
struct ProbeState {
    frames: u64,
    pad: [u64; PAD],
}

static PROBE_REPORTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

struct Probe;

impl IntoElement for Probe {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Probe {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        Some("probe".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        window.with_element_state::<ProbeState, _>(id.unwrap(), |prev, _| {
            let fresh = prev.is_none();
            let s = prev.unwrap_or(ProbeState { frames: 0, pad: [PAD as u64; PAD] });
            let ok = s.pad.len() == PAD && s.pad.iter().all(|&v| v == PAD as u64);
            use std::sync::atomic::Ordering::Relaxed;
            if !ok || (s.frames >= 1 && PROBE_REPORTED.fetch_add(1, Relaxed) == 0) {
                eprintln!(
                    "hot-ui[{TEXT}] probe element state: fresh_at_mount={fresh} frames={} ok={ok} pad0={}",
                    s.frames, s.pad[0]
                );
            }
            ((), ProbeState { frames: s.frames + 1, ..s })
        })
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        // Keep frames coming so the probe runs after every reload.
        window.request_animation_frame();
    }
}
