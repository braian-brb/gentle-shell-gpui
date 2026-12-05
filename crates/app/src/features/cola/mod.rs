//! zanagsu: the integration queue panel. It runs
//! `~/Dev/zanagsu.dots/claude/integra/cola.sh json` on the background
//! executor every 2 s and shows the batches in flight, what waits, the last
//! results and each repo's live build. A failed read shows "unavailable".
//!
//! The read lives in the app-wide [`ColaEstado`] global (one poll per
//! process, from startup), so the rail dot shows before the panel is ever
//! opened; every window and panel observes that same global.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;

use crate::shared::{language, ui};

const POLL: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Vivo {
    pub estado: Option<String>,
    pub sha: Option<String>,
    pub rebuild: Option<bool>,
    pub pronto: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Repo {
    pub repo: String,
    pub paso: Option<String>,
    pub paso_desde: Option<i64>,
    #[serde(default)]
    pub pronto_s: Option<i64>,
    #[serde(default)]
    pub vivo: Vivo,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Pedido {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub rama: String,
    #[serde(default)]
    pub estado: String,
    #[serde(default)]
    pub motivo: String,
    #[serde(default)]
    pub t: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Estado {
    #[serde(default)]
    pub repos: Vec<Repo>,
    #[serde(default)]
    pub pendiente: Vec<Pedido>,
    #[serde(default)]
    pub en_curso: Vec<Pedido>,
    #[serde(default)]
    pub hecho: Vec<Pedido>,
}

/// The queue as last read, shared by every window: the rail dot and the panel.
#[derive(Default)]
pub struct ColaEstado {
    estado: Option<Estado>,
    /// Whether at least one read finished (before that: "loading").
    leido: bool,
    _poll: Option<Task<()>>,
}

impl Global for ColaEstado {}

impl ColaEstado {
    /// Something is in flight: the rail icon shows a dot.
    pub fn en_curso(&self) -> bool {
        self.estado
            .as_ref()
            .is_some_and(|e| !e.en_curso.is_empty() || e.repos.iter().any(|r| r.paso.is_some()))
    }

    /// Whether the queue has something in flight (false before [`init`]).
    pub fn busy(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(Self::en_curso)
    }
}

/// Starts the one poll of the process. Observers are told only when the
/// read changes, so an idle queue redraws nothing.
pub fn init(cx: &mut App) {
    if cx.has_global::<ColaEstado>() {
        return;
    }
    cx.set_global(ColaEstado::default());
    let poll = cx.spawn(async move |cx| {
        loop {
            let estado = cx.background_executor().spawn(async { leer() }).await;
            cx.update(|cx| {
                let actual = cx.global::<ColaEstado>();
                if !actual.leido || actual.estado != estado {
                    cx.update_global::<ColaEstado, _>(|g, _| {
                        g.estado = estado;
                        g.leido = true;
                    });
                }
            });
            cx.background_executor().timer(POLL).await;
        }
    });
    cx.global_mut::<ColaEstado>()._poll = Some(poll);
}

fn leer() -> Option<Estado> {
    let home = std::env::var_os("HOME")?;
    let script = std::path::Path::new(&home).join("Dev/zanagsu.dots/claude/integra/cola.sh");
    let out = std::process::Command::new("sh")
        .arg(script)
        .arg("json")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn ahora() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn dur(seg: i64) -> String {
    let seg = seg.max(0);
    if seg < 60 {
        format!("{seg}s")
    } else if seg < 3600 {
        format!("{}m{:02}s", seg / 60, seg % 60)
    } else {
        format!("{}h{:02}m", seg / 3600, (seg % 3600) / 60)
    }
}

fn recortar(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// The panel's close button was pressed.
pub struct Close;

pub struct ColaPanel {
    _cola: Subscription,
    _tick: Task<()>,
}

impl EventEmitter<Close> for ColaPanel {}

impl ColaPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        init(cx);
        let cola = cx.observe_global::<ColaEstado>(|_, cx| cx.notify());
        // Elapsed times move every second between reads.
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this
                    .update(cx, |_, cx| {
                        if ColaEstado::busy(cx) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            _cola: cola,
            _tick: tick,
        }
    }

    fn seccion(titulo: impl Into<SharedString>) -> Div {
        div()
            .pt_3()
            .pb_1()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ui::muted())
            .child(titulo.into())
    }

    fn fila(repo: &str, rama: &str, derecha: String) -> Div {
        h_flex()
            .gap_2()
            .py_0p5()
            .text_sm()
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(ui::muted())
                    .child(repo.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(ui::fg())
                    .child(rama.to_string()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(derecha),
            )
    }

    fn cuerpo(cx: &App) -> AnyElement {
        let cola = cx.try_global::<ColaEstado>();
        let Some(e) = cola.and_then(|c| c.estado.as_ref()) else {
            let key = if cola.is_some_and(|c| c.leido) {
                "cola.unavailable"
            } else {
                "cola.loading"
            };
            return div()
                .pt_10()
                .px_4()
                .text_sm()
                .text_center()
                .text_color(ui::muted())
                .child(language::text(cx, key))
                .into_any_element();
        };
        let now = ahora();
        let mut col = v_flex().px_3().pb_4();

        col = col.child(Self::seccion(language::text(cx, "cola.in_flight")));
        if e.en_curso.is_empty() {
            col = col.child(
                div()
                    .text_sm()
                    .text_color(ui::faint())
                    .child(language::text(cx, "cola.idle")),
            );
        }
        for p in &e.en_curso {
            let repo = e.repos.iter().find(|r| r.repo == p.repo);
            let paso = repo.and_then(|r| r.paso.clone());
            let desde = repo.and_then(|r| r.paso_desde);
            let paso_txt = match (&paso, desde) {
                (Some(paso), Some(desde)) => format!(
                    "{} {}",
                    language::text(cx, clave_paso(paso)),
                    dur(now - desde)
                ),
                (Some(paso), None) => language::text(cx, clave_paso(paso)).to_string(),
                _ => String::new(),
            };
            // Vivo primero: si el vivo pronto del lote ya está y el gate corre,
            // la fila dice «✓ vivo en 20s · gate 2m55s» en vez de paso y total.
            let pronto = repo
                .and_then(|r| r.pronto_s)
                .filter(|_| matches!(paso.as_deref(), Some("probar" | "subir")));
            if let Some(pronto) = pronto {
                let gate = desde.map(|d| dur(now - d)).unwrap_or_default();
                col = col.child(
                    v_flex()
                        .child(Self::fila(&p.repo, &p.rama, String::new()))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .pl_2()
                                .text_xs()
                                .child(div().text_color(ui::success()).child(format!(
                                    "✓ {} {}",
                                    language::text(cx, "cola.live_in"),
                                    dur(pronto)
                                )))
                                .child(div().text_color(ui::muted()).child(format!(
                                    "· {} {}",
                                    language::text(cx, "cola.gate"),
                                    gate
                                ))),
                        ),
                );
                continue;
            }
            col = col.child(
                v_flex()
                    .child(Self::fila(
                        &p.repo,
                        &p.rama,
                        format!("{} {}", language::text(cx, "cola.total"), dur(now - p.t)),
                    ))
                    .when(!paso_txt.is_empty(), |d| {
                        d.child(
                            h_flex()
                                .gap_1p5()
                                .pl_2()
                                .text_xs()
                                .text_color(ui::warning())
                                .child(ui::pulse(
                                    div()
                                        .flex_shrink_0()
                                        .size(rems(6. / 16.))
                                        .rounded_full()
                                        .bg(ui::warning()),
                                ))
                                .child(paso_txt),
                        )
                    }),
            );
        }

        if !e.pendiente.is_empty() {
            col = col.child(Self::seccion(language::text(cx, "cola.pending")));
            for p in &e.pendiente {
                col = col.child(Self::fila(
                    &p.repo,
                    &p.rama,
                    format!("{} {}", language::text(cx, "cola.waiting"), dur(now - p.t)),
                ));
            }
        }

        if !e.hecho.is_empty() {
            col = col.child(Self::seccion(language::text(cx, "cola.done")));
            for p in e.hecho.iter().rev().take(5) {
                let ok = matches!(p.estado.as_str(), "integrada" | "seco-verde");
                let (marca, color) = match p.estado.as_str() {
                    "integrada" | "seco-verde" => ("✓", ui::success()),
                    "reemplazada" => ("○", ui::faint()),
                    _ => ("✗", ui::danger()),
                };
                col = col.child(
                    v_flex()
                        .py_0p5()
                        .child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(div().flex_shrink_0().text_color(color).child(marca))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(ui::fg())
                                        .child(format!("{} · {}", p.repo, p.rama)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(ui::muted())
                                        .child(format!(
                                            "{} {}",
                                            language::text(cx, "cola.ago"),
                                            dur(now - p.t)
                                        )),
                                ),
                        )
                        .when(!ok && !p.motivo.trim().is_empty(), |d| {
                            d.child(
                                div()
                                    .pl_5()
                                    .text_xs()
                                    .truncate()
                                    .text_color(ui::muted())
                                    .child(recortar(&p.motivo, 80)),
                            )
                        }),
                );
            }
        }

        col = col.child(Self::seccion(language::text(cx, "cola.live")));
        for r in &e.repos {
            let v = &r.vivo;
            let (estado, color) = match v.estado.as_deref() {
                Some("ok") => ("ok", ui::success()),
                Some("hot-rojo") => ("hot-rojo", ui::warning()),
                Some("fallo") => ("fallo", ui::danger()),
                _ => ("—", ui::faint()),
            };
            let mut extra = Vec::new();
            if v.rebuild == Some(true) {
                extra.push(language::text(cx, "cola.rebuild").to_string());
            }
            if let Some(pronto) = &v.pronto {
                extra.push(format!(
                    "{} {} {}",
                    language::text(cx, "cola.early"),
                    pronto,
                    language::text(cx, "cola.no_gate")
                ));
            }
            col = col.child(
                v_flex()
                    .py_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(ui::fg())
                                    .child(r.repo.clone()),
                            )
                            .child(div().flex_shrink_0().text_color(color).child(estado))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(ui::muted())
                                    .child(v.sha.clone().unwrap_or_default()),
                            ),
                    )
                    .children(extra.into_iter().map(|t| {
                        div()
                            .pl_2()
                            .text_xs()
                            .truncate()
                            .text_color(ui::warning())
                            .child(t)
                    })),
            );
        }
        col.into_any_element()
    }
}

impl Render for ColaPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("ColaPanel");
        let title = language::text(cx, "cola.title");
        let hide = language::text(cx, "agents_dock.hide");
        v_flex()
            .debug_selector(|| "cola-panel".into())
            .size_full()
            .min_h_0()
            .child(
                ui::screen_header()
                    .child(
                        Icon::new(IconName::GitMerge)
                            .small()
                            .text_color(ui::muted()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::fg())
                            .child(title),
                    )
                    .when(ColaEstado::busy(cx), |d| {
                        d.child(ui::pulse(
                            div()
                                .flex_shrink_0()
                                .size(rems(6. / 16.))
                                .rounded_full()
                                .bg(ui::warning()),
                        ))
                    })
                    .child(
                        gpui_kit::component::button::Button::new("cola-close")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .tooltip(hide)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Close))),
                    ),
            )
            .child(
                div()
                    .id("cola-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(Self::cuerpo(cx)),
            )
    }
}

fn clave_paso(paso: &str) -> &'static str {
    match paso {
        "lote" => "cola.step.lote",
        "pronto" => "cola.step.pronto",
        "probar" => "cola.step.probar",
        _ => "cola.step.subir",
    }
}
