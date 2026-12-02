# crates/hot: recarga en el lugar de una UI gpui

`hot-base` (ventana fija) carga `libhot_ui.so` (dylib de Rust) y, cuando cambia, carga la build nueva con otro nombre y cambia la vista raíz en la misma ventana. GPUI vive una sola vez en `libhot_gpui.so`, compilado desde gpui-pre 0.3.11 con el parche `zanagsu/hot-gpui.patch` (modo hot). Pruebas, en un sway headless propio y fuera del sandbox: `sh zanagsu/e2e-hot-gen.sh` (protocolo actual, metadata constante), `sh zanagsu/e2e-hot-ui.sh` (misma ventana) y `sh zanagsu/e2e-hot-reg.sh` (el protocolo anterior, con `-C metadata` por build).

Antes de compilar este workspace: `sh zanagsu/hot-gpui-patch.sh` (copia gpui-pre del registry a `crates/hot/target/gpui-pre`, ignorado por git, y aplica el parche; `crates/hot/Cargo.toml` tiene `[patch.crates-io]` apuntando ahí). El workspace raíz de la app no se entera.

## Protocolo de recarga (metadata constante)

Política: la build vieja no se descarga nunca (su código queda mapeado). Con metadata constante, un tipo de la UI tiene el mismo `TypeId` en la build vieja y en la nueva, así que lo viejo y lo nuevo comparten globals, acciones y estado de elementos. Eso es seguro solo si, después del desmontaje, ningún código viejo sigue corriendo y gpui no le pasa a la build nueva datos con layout viejo. El parche de gpui se encarga de las dos cosas.

**Qué agrega el parche** (`gpui::hot` y `App::hot_reset`):
- Generación de tareas: tras `gpui::hot::enable()`, cada `spawn` (foreground, background, `spawn_when_idle`, `SendForegroundExecutor`, `timer`) se etiqueta con la generación actual, salvo que se lance en modo estable. Un guardián envuelve el futuro: si la generación cambió, suelta el futuro en vez de hacerle poll. Modo estable: dentro de `gpui::hot::stable(|| ..)` o durante el poll de una tarea estable (lo que lanza una tarea estable es estable). `gpui::hot::ui(|| ..)` vuelve al modo UI. Fuera de esos ámbitos (handlers de eventos, observers, render) el modo es UI.
- `App::hot_reset()`: sube la generación; vacía `cx.on_action` globales, `observe_new`, `observe_global`, observadores de teclas, interceptores, layout de teclado, displays, sleep/wake, ciclo de vida, memoria, quit, restart y cierre de ventana; saca todos los globals; descarta los `defer` y avisos de globals pendientes y el caché de assets en carga; vacía los atajos; re-registra las acciones por nombre con las de la build más nueva (reemplazo, sin panic); y en cada ventana `Window::hot_reset()`: vacía el frame dibujado y el siguiente (estado de elementos indexado por `TypeId`, listeners de mouse, dispatch tree, hitboxes, input handlers) y los observadores de la ventana (foco, bounds, apariencia, activación, visibilidad...).

**Qué hace la base:** `gpui::hot::enable()` al arrancar; todo lo suyo (abrir la ventana, el watcher del `.so`, sus timers) corre en `gpui::hot::stable`. Al recargar: carga la copia nueva del `.so` → `cx.hot_reset()` → vuelve a registrar sus propios callbacks y globals (en la prueba no tiene; en la app real, `gpui_kit::init`) → `gpui::hot::ui(|| hot_ui_mount(window, cx))` dentro de `window.update` → reemplaza la vista raíz → no hace `dlclose`.

**Qué hace `hot_ui_mount`:** `bind_keys` (los atajos ya están vacíos), `set_global` de sus globals, crea la vista raíz, `window.focus`. Ya no hace falta `-C metadata` por build: `cargo build -p <ui>` normal, con compilación incremental.

## Reglas que quedan para el código de la UI

1. **Nada de `std::thread::spawn` ni `thread_local!` con estado propio en la UI.** El guardián solo corta tareas de los executors de gpui; un thread de la UI sigue corriendo código viejo contra globals que, con metadata constante, comparten `TypeId` con los nuevos (inferencia, no probado).
2. **La UI no se suscribe con `.detach()` a entidades de la base** (`cx.subscribe`/`cx.observe`/`on_release` sobre una entidad estable). Esos sets se indexan por `EntityId`, no se vacían en el reset (también los usa la parte estable) y el callback viejo seguiría corriendo. Las suscripciones a entidades de la UI mueren con la entidad.
3. **La base no guarda entidades ni datos con tipos de la UI** (ni en globals ni en sus vistas, salvo el `AnyView` raíz que reemplaza): con metadata constante, un `downcast` de una entidad vieja a un tipo nuevo daría el layout viejo (inferencia).
4. **Lo que la base necesita que siga vivo se registra en modo estable** (`gpui::hot::stable`) y se vuelve a registrar después de cada `hot_reset` si es un callback o global. Una tarea interna de gpui lanzada desde un handler de la UI (carga de imagen, etc.) es de la UI y muere al recargar: la build nueva la vuelve a pedir.
5. **Acciones por nombre:** el reset re-registra con el constructor de la build más nueva (inventory itera primero lo último registrado; inferencia por el orden de inventory, el e2e solo comprueba que no hay panic y que la tecla llega a la build nueva). Una acción que se borra en la build nueva queda registrada con el constructor viejo.
6. **Un solo crate recargado no es requisito** con este protocolo: la metadata no cambia, cualquier crate de la UI se recompila incremental.

Nota del e2e: cada `wtype` crea un teclado virtual nuevo y gpui puede perder su primera tecla. Por eso cada combinación va precedida de un `Shift_L` de descarte.
