# crates/hot: recarga en el lugar de una UI gpui

`hot-base` (ventana fija) carga `libhot_ui.so` (dylib de Rust) y, cuando cambia, carga la build nueva con otro nombre y cambia la vista raíz en la misma ventana. GPUI vive una sola vez en `libhot_gpui.so`. Pruebas: `sh zanagsu/e2e-hot-ui.sh` (misma ventana) y `sh zanagsu/e2e-hot-reg.sh` (convivencia de builds, este documento). Ambas en un sway headless propio, fuera del sandbox.

## Protocolo de recarga

Política: la build vieja no se descarga nunca (su código queda mapeado: vtables, closures y tareas viejas siguen siendo válidas). Lo que hay que evitar es que lo viejo se mezcle con lo nuevo.

**Qué exporta la UI:** solo `hot_ui_mount(&mut Window, &mut App) -> AnyView`. No hace falta un `unregister`: todo lo que la UI deja vivo cuelga de la vista raíz, y la base la suelta.

**Cómo se compila cada build:** `cargo rustc -p <ui> -- -C metadata=<n>` con un `<n>` distinto por build. Así los tipos de la UI tienen otro `TypeId` y lo viejo y lo nuevo no comparten globals ni acciones.

**Qué hace la base:** carga la copia nueva del `.so` → llama a `hot_ui_mount` dentro de `window.update` → reemplaza la vista raíz (se suelta la vieja y, con ella, sus tareas y observers) → no hace `dlclose`.

**Qué hace `hot_ui_mount`, en orden:** `cx.clear_key_bindings()` y vuelve a hacer `bind_keys` → hace `set_global` de cada global propio antes de leerlo → crea la vista raíz, que es dueña de las tareas y suscripciones → `window.focus` en la vista.

## Reglas para el código de la UI (cada una medida en `e2e-hot-reg.sh`)

1. **Un `-C metadata` por build.** Sin eso, `TypeId(State)` es igual en v1 y v2 (`0x0476…284d` las dos), aunque `size_of` pase de 16 a 520. El `observe_global` de v1, que sigue vivo, leyó el `State` de v2 con el layout de v1 (`pad=1` cuando el real tiene 64): eso es confusión de tipos, o sea memoria corrupta. Con `-C metadata=hotbuild3`, v3 tiene otro `TypeId` (`0xec22…9463`) y `previous State present=false`. Límite: solo cambian los tipos del crate que se compila con ese flag, así que lo que se recarga va en un solo crate, o cada crate recargado lleva su metadata.
2. **Atajos con `clear_key_bindings` + `bind_keys` en cada montaje, y acciones con `on_action` del elemento (en la vista), no `cx.on_action`.** Medido: después de recargar, `ctrl-p` disparó v1=0 y v2=1. Las acciones de una build recargada no entran al registro por nombre (`load_actions` corre una vez y `insert_action` hace panic con un nombre repetido). Para despachar no hace falta: la tecla lleva la acción ya armada y el handler se busca por `TypeId`. Lo que no anda es construir una acción por nombre (keymap JSON, paleta de comandos) para una acción nueva. Si hace falta, se arma con un `Box<dyn Action>` desde la UI y no por nombre (inferencia, no probado).
3. **Nada de `cx.on_action` global en la UI.** GPUI no tiene forma de sacarlo. En la prueba disparó solo el de v2 (v1=0), pero el listener de v1 queda registrado para siempre y, sin la regla 1, comparte `TypeId` con el nuevo.
4. **Tareas y suscripciones cuelgan de la vista raíz** (`cx.spawn` / `observe_global` de `Context<Root>`), nunca `App::spawn(..).detach()` ni `App::observe_global(..).detach()`. Medido: la tarea con timer de la vista de v1 terminó sola al recargar (`this.update` da error y la tarea sale del loop) y su `observe_global` no volvió a correr. Las de `App` siguen corriendo para siempre (v1 seguía con `tick` en v3).
5. **Los globals se pisan antes de leerlos** (`set_global` al principio de `hot_ui_mount`). Con la regla 1 el global viejo queda huérfano, con su propio `TypeId`, y no molesta. Sin la regla 1, pisarlo es lo único que evita leer el layout viejo, pero no frena a las tareas viejas que lo lean después (regla 4).
6. **Entidades:** una entidad vieja que siga viva (por ejemplo, la tiene un global de la base) corre código de v1 contra datos de v1. Mientras no pase a un tipo nuevo (por la regla 1 no hay `downcast` que funcione), es seguro. Esto es inferencia: no hay un caso en el e2e.
7. **Los threads de `std::thread::spawn` y los `thread_local!`** no cuelgan de nada: siguen corriendo con su código viejo. Tienen que ser de la base (no de la UI) o tener un canal que se corta cuando se suelta la vista (inferencia, no probado).

Nota del e2e: cada `wtype` crea un teclado virtual nuevo y gpui puede perder su primera tecla. Por eso cada combinación va precedida de un `Shift_L` de descarte.
