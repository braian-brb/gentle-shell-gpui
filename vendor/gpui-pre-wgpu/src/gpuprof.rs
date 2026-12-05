//! Per-frame primitive profile, toggled by the file
//! `$XDG_RUNTIME_DIR/gentle-shell-gpui-gpuprof` (its existence is checked at
//! most once a second). While it exists, one line per second goes to
//! `$XDG_RUNTIME_DIR/gentle-shell-gpui-gpuprof.log`: frames/s, batches per type
//! per frame, and covered area per type over the viewport area (overdraw).
//! A line `skip=shadows,paths,quads,sprites,underlines` (any subset) in the
//! file stops drawing those types, for A/B measurements.

use gpui::{Bounds, PrimitiveBatch, ScaledPixels, Scene};
use std::cell::RefCell;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FILE: &str = "gentle-shell-gpui-gpuprof";

#[derive(Default, Clone, Copy)]
pub(crate) struct Skip {
    pub quads: bool,
    pub shadows: bool,
    pub paths: bool,
    pub sprites: bool,
    pub underlines: bool,
}

impl Skip {
    fn parse(text: &str) -> Self {
        let mut skip = Skip::default();
        for line in text.lines() {
            let Some(list) = line.trim().strip_prefix("skip=") else {
                continue;
            };
            for item in list.split(',') {
                match item.trim() {
                    "quads" => skip.quads = true,
                    "shadows" => skip.shadows = true,
                    "paths" => skip.paths = true,
                    "sprites" => skip.sprites = true,
                    "underlines" => skip.underlines = true,
                    _ => {}
                }
            }
        }
        skip
    }

    fn label(&self) -> String {
        let mut out = Vec::new();
        for (on, name) in [
            (self.quads, "quads"),
            (self.shadows, "shadows"),
            (self.paths, "paths"),
            (self.sprites, "sprites"),
            (self.underlines, "underlines"),
        ] {
            if on {
                out.push(name);
            }
        }
        if out.is_empty() {
            "-".into()
        } else {
            out.join(",")
        }
    }
}

// Batch slots: quads, shadows, paths, underlines, mono, subpixel, poly.
// Area slots: quads, shadows, paths, underlines, sprites.
#[derive(Default)]
struct Acc {
    frames: u64,
    batches: [u64; 7],
    area: [f64; 5],
    quads_masked: f64,
    /// Longest gap between two frames, and gaps over 25 ms (dropped frames
    /// while something asks for every refresh).
    gap_max: Duration,
    long_gaps: u32,
}

struct State {
    next_check: Instant,
    enabled: bool,
    skip: Skip,
    dump: bool,
    next_dump: Instant,
    window_start: Instant,
    last_frame: Option<Instant>,
    acc: Acc,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

fn covered(b: &Bounds<ScaledPixels>, margin: f32, vp: [f32; 2]) -> f64 {
    let x0 = (b.origin.x.0 - margin).max(0.0);
    let y0 = (b.origin.y.0 - margin).max(0.0);
    let x1 = (b.origin.x.0 + b.size.width.0 + margin).min(vp[0]);
    let y1 = (b.origin.y.0 + b.size.height.0 + margin).min(vp[1]);
    ((x1 - x0).max(0.0) * (y1 - y0).max(0.0)) as f64
}

/// Called once per frame. Returns `None` when profiling is off (the usual
/// case: one `Instant::now()` per frame), else what to skip drawing.
pub(crate) fn frame(scene: &Scene, viewport: [f32; 2]) -> Option<Skip> {
    STATE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let now = Instant::now();
        let st = slot.get_or_insert_with(|| State {
            next_check: now,
            enabled: false,
            skip: Skip::default(),
            dump: false,
            next_dump: now,
            window_start: now,
            last_frame: None,
            acc: Acc::default(),
        });
        if now >= st.next_check {
            st.next_check = now + Duration::from_secs(1);
            let text = dir().and_then(|d| std::fs::read_to_string(d.join(FILE)).ok());
            let was = st.enabled;
            st.enabled = text.is_some();
            st.skip = text.as_deref().map(Skip::parse).unwrap_or_default();
            st.dump = text.as_deref().is_some_and(|t| t.lines().any(|l| l.trim() == "dump"));
            if st.enabled && !was {
                st.last_frame = None;
                st.window_start = now;
                st.acc = Acc::default();
            }
        }
        if !st.enabled {
            return None;
        }

        let acc = &mut st.acc;
        acc.frames += 1;
        if let Some(last) = st.last_frame.replace(now) {
            let gap = now.duration_since(last);
            acc.gap_max = acc.gap_max.max(gap);
            if gap > Duration::from_millis(25) {
                acc.long_gaps += 1;
            }
        }
        for batch in scene.batches() {
            let slot = match batch {
                PrimitiveBatch::Quads(_) => 0,
                PrimitiveBatch::Shadows(_) => 1,
                PrimitiveBatch::Paths(range) if range.is_empty() => continue,
                PrimitiveBatch::Paths(_) => 2,
                PrimitiveBatch::Underlines(_) => 3,
                PrimitiveBatch::MonochromeSprites { .. } => 4,
                PrimitiveBatch::SubpixelSprites { .. } => 5,
                PrimitiveBatch::PolychromeSprites { .. } => 6,
                PrimitiveBatch::Surfaces(_) => continue,
            };
            acc.batches[slot] += 1;
        }
        let vp_area = (viewport[0] * viewport[1]).max(1.0) as f64;
        let sum = |it: &mut dyn Iterator<Item = f64>| it.sum::<f64>() / vp_area;
        acc.area[0] += sum(&mut scene.quads.iter().map(|q| covered(&q.bounds, 0.0, viewport)));
        // What the quads rasterize since the vertex shader cuts them to their mask.
        acc.quads_masked += sum(&mut scene.quads.iter().map(|q| {
            covered(&q.bounds.intersect(&q.content_mask.bounds), 0.0, viewport)
        }));
        acc.area[1] += sum(&mut scene
            .shadows
            .iter()
            .map(|s| covered(&s.bounds, 3.0 * s.blur_radius.0, viewport)));
        acc.area[2] += sum(&mut scene.paths.iter().map(|p| covered(&p.bounds, 0.0, viewport)));
        acc.area[3] += sum(&mut scene
            .underlines
            .iter()
            .map(|u| covered(&u.bounds, 0.0, viewport)));
        acc.area[4] += sum(&mut scene
            .monochrome_sprites
            .iter()
            .map(|s| covered(&s.bounds, 0.0, viewport))
            .chain(scene.subpixel_sprites.iter().map(|s| covered(&s.bounds, 0.0, viewport)))
            .chain(scene.polychrome_sprites.iter().map(|s| covered(&s.bounds, 0.0, viewport))));

        // A line `dump` writes the biggest quads (as rasterized, cut to their
        // mask) of this frame to `<FILE>-dump.log`, once per second.
        if st.dump && now >= st.next_dump {
            st.next_dump = now + Duration::from_secs(1);
            let mut big: Vec<(f64, usize)> = scene
                .quads
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    let a = covered(&q.bounds.intersect(&q.content_mask.bounds), 0.0, viewport);
                    (a / vp_area, i)
                })
                .collect();
            big.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut out = String::new();
            for (share, i) in big.into_iter().take(20) {
                let q = &scene.quads[i];
                out.push_str(&format!(
                    "{share:.2} order={} bounds={:?} mask={:?} bg={:?} border={:?} widths={:?} radii={:?}\n",
                    q.order, q.bounds, q.content_mask.bounds, q.background, q.border_color, q.border_widths, q.corner_radii
                ));
            }
            if let Some(d) = dir() {
                let _ = std::fs::write(d.join(format!("{FILE}-dump.log")), out);
            }
        }
        let elapsed = now.duration_since(st.window_start);
        if elapsed >= Duration::from_secs(1) {
            let n = acc.frames.max(1) as f64;
            let b = |i: usize| acc.batches[i] as f64 / n;
            let a = |i: usize| acc.area[i] / n;
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let line = format!(
                "t={ts} fps={:.1} gap_max={:.0}ms long={} vp={}x{} batches quads={:.1} shadows={:.1} paths={:.1} underlines={:.1} mono={:.1} subpx={:.1} poly={:.1} path_clears={:.1} | overdraw quads={:.2} (masked {:.2}) shadows={:.2} paths={:.2} underlines={:.2} sprites={:.2} total={:.2} | skip={}\n",
                acc.frames as f64 / elapsed.as_secs_f64(),
                acc.gap_max.as_secs_f64() * 1000.,
                acc.long_gaps,
                viewport[0],
                viewport[1],
                b(0),
                b(1),
                b(2),
                b(3),
                b(4),
                b(5),
                b(6),
                b(2),
                a(0),
                acc.quads_masked / n,
                a(1),
                a(2),
                a(3),
                a(4),
                (0..5).map(a).sum::<f64>(),
                st.skip.label(),
            );
            if let Some(d) = dir() {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(d.join(format!("{FILE}.log")))
                {
                    let _ = f.write_all(line.as_bytes());
                }
            }
            st.window_start = now;
            st.acc = Acc::default();
        }
        Some(st.skip)
    })
}
